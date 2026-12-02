mod common;

use std::sync::Arc;

use laravel::cache;
use laravel::event;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_google_ads_conversions::{
    ConversionRecord, ConversionRecorded, ConversionStatus, ConversionsSynced,
    GoogleAdsConversions, Lead, LeadStore, RecordConversion, UserDataInput,
};

fn app_enhanced() -> Application {
    common::configure_with(|cfg| {
        cfg.enhanced_conversions.enabled = true;
        cfg.enhanced_conversions.default_country_calling_code = Some("1".to_owned());
    })
    .create()
}

#[laravel::test(app = common::create)]
async fn tracker_buffers_in_sharded_dirty_buckets_and_syncs_with_dedup(
    app: Application,
) -> laravel::Result<()> {
    let events = event::fake();
    let tracker = app.resolve::<GoogleAdsConversions>().await;

    let ok = tracker
        .record(
            RecordConversion::new("Purchase")
                .value(99.0)
                .currency("USD")
                .order_id("ORD-1")
                .gclid("gclid-sync-1")
                .conversion_timestamp(1_700_000_000),
        )
        .await?;
    assert!(ok);
    events.assert_dispatched::<ConversionRecorded>();

    // Duplicate (same event, timestamp, order_id) should be deduplicated during sync
    tracker
        .record(
            RecordConversion::new("Purchase")
                .value(99.0)
                .currency("USD")
                .order_id("ORD-1")
                .gclid("gclid-sync-1")
                .conversion_timestamp(1_700_000_000),
        )
        .await?;

    assert_eq!(
        tracker.pending_click_ids().await?,
        vec!["gclid-sync-1".to_owned()]
    );

    tracker.sync_to_database().await?;
    events.assert_dispatched::<ConversionsSynced>();
    assert!(tracker.pending_click_ids().await?.is_empty());

    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let lead = store
        .find_by_click_id("gclid-sync-1")
        .await?
        .expect("lead synced");
    assert_eq!(lead.conversions_slice().len(), 1);
    assert_eq!(
        lead.conversions_slice()[0].order_id.as_deref(),
        Some("ORD-1")
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn sync_drains_legacy_unsharded_dirty_set_and_separates_gbraid_wbraid(
    app: Application,
) -> laravel::Result<()> {
    let tracker = app.resolve::<GoogleAdsConversions>().await;

    let legacy_entry = vec![ConversionRecord {
        event: "Quote".to_owned(),
        timestamp: 1_700_000_100,
        value: Some(25.0),
        currency: "USD".to_owned(),
        status: ConversionStatus::Pending,
        gclid: None,
        gbraid: Some("0AAAAAgbraid-legacy".to_owned()),
        wbraid: None,
        order_id: None,
        identifier_only: false,
        consent: None,
        user_identifiers: None,
        retry_count: None,
        error: None,
        uploaded_at: None,
        failed_at: None,
        rejected_at: None,
    }];

    cache::put(
        &format!("{}0AAAAAgbraid-legacy", GoogleAdsConversions::CACHE_PREFIX),
        &legacy_entry,
        1.day(),
    )
    .await?;
    cache::put(
        GoogleAdsConversions::DIRTY_SET_KEY,
        &vec!["0AAAAAgbraid-legacy".to_owned()],
        1.day(),
    )
    .await?;

    tracker.sync_to_database().await?;

    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let lead = store
        .find_by_click_id("0AAAAAgbraid-legacy")
        .await?
        .expect("gbraid lead persisted");
    assert_eq!(lead.gbraid.as_deref(), Some("0AAAAAgbraid-legacy"));
    assert_eq!(lead.gclid, None);

    Ok(())
}

#[laravel::test(app = app_enhanced)]
async fn enhanced_conversions_falls_back_to_visitor_key_and_erases_on_forget(
    app: Application,
) -> laravel::Result<()> {
    let tracker = app.resolve::<GoogleAdsConversions>().await;
    let store = app.resolve::<Arc<dyn LeadStore>>().await;

    let mut params = RecordConversion::new("Lead Form").user_identifiers(UserDataInput {
        email: Some("Visitor@Example.com".to_owned()),
        phone: None,
        phone_number: None,
    });
    params.request_visitor_id = Some("vis-uuid-123".to_owned());

    assert!(tracker.record(params).await?);
    tracker.sync_to_database().await?;

    let leads = store.find_all_by_visitor_id("vis-uuid-123").await?;
    assert_eq!(leads.len(), 1);
    assert!(leads[0].conversions_slice()[0].identifier_only);

    // Record another buffered conversion before erasing
    let mut params2 = RecordConversion::new("Second Event").user_identifiers(UserDataInput {
        email: Some("Visitor@Example.com".to_owned()),
        phone: None,
        phone_number: None,
    });
    params2.request_visitor_id = Some("vis-uuid-123".to_owned());
    tracker.record(params2).await?;

    let deleted = tracker.forget_visitor("vis-uuid-123").await?;
    assert_eq!(deleted, 1);
    assert!(tracker.pending_click_ids().await?.is_empty());
    assert!(
        store
            .find_all_by_visitor_id("vis-uuid-123")
            .await?
            .is_empty()
    );

    Ok(())
}

#[laravel::test(app = common::create)]
async fn prune_expired_holds_back_pending_and_failed_conversions(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;

    // Create 3 leads now, then advance clock 95 days
    let mut failed_lead = Lead::new();
    failed_lead.gclid = Some("gclid-old-failed".to_owned());
    failed_lead.conversions = Some(vec![ConversionRecord {
        event: "Quote".to_owned(),
        timestamp: 1_700_000_000,
        value: None,
        currency: "USD".to_owned(),
        status: ConversionStatus::Failed,
        gclid: Some("gclid-old-failed".to_owned()),
        gbraid: None,
        wbraid: None,
        order_id: None,
        identifier_only: false,
        consent: None,
        user_identifiers: None,
        retry_count: Some(1),
        error: Some("temp".to_owned()),
        uploaded_at: None,
        failed_at: Some(1_700_000_000),
        rejected_at: None,
    }]);
    store.save(&mut failed_lead).await?;

    let mut rejected_lead = Lead::new();
    rejected_lead.gclid = Some("gclid-old-rejected".to_owned());
    rejected_lead.conversions = Some(vec![ConversionRecord {
        event: "Quote".to_owned(),
        timestamp: 1_700_000_000,
        value: None,
        currency: "USD".to_owned(),
        status: ConversionStatus::Rejected,
        gclid: Some("gclid-old-rejected".to_owned()),
        gbraid: None,
        wbraid: None,
        order_id: None,
        identifier_only: false,
        consent: None,
        user_identifiers: None,
        retry_count: Some(5),
        error: Some("perm".to_owned()),
        uploaded_at: None,
        failed_at: None,
        rejected_at: Some(1_700_000_000),
    }]);
    store.save(&mut rejected_lead).await?;

    app.travel(95.days());

    let deleted = store.prune_expired(90, false).await?;
    assert_eq!(deleted, 1);

    assert!(store.find_by_click_id("gclid-old-failed").await?.is_some());
    assert!(
        store
            .find_by_click_id("gclid-old-rejected")
            .await?
            .is_none()
    );

    Ok(())
}
