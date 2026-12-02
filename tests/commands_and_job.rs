mod common;

use std::sync::Arc;

use laravel::cache;
use laravel::http::client;
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use laravel_google_ads_conversions::{
    ConversionRecord, ConversionStatus, EventConfig, GoogleAdsConversions, GoogleAdsSetup, Lead,
    LeadStore, UploadPendingConversions,
};
use serde_json::json;

fn app_configured() -> Application {
    common::configure_with(|cfg| {
        cfg.customer_id = "1234567890".to_owned();
        cfg.developer_token = Some("dev-tok".to_owned());
        cfg.client_id = Some("cid".to_owned());
        cfg.client_secret = Some("csec".to_owned());
        cfg.refresh_token = Some("rtok".to_owned());
        cfg.events.insert(
            "Quote".to_owned(),
            EventConfig::Action("444555666".to_owned()),
        );
    })
    .create()
}

#[laravel::test(app = common::create)]
async fn sync_command_flushes_cache_buffer(app: Application) -> laravel::Result<()> {
    let entry = vec![ConversionRecord {
        event: "Quote".to_owned(),
        timestamp: 1_700_000_000,
        value: Some(50.0),
        currency: "USD".to_owned(),
        status: ConversionStatus::Pending,
        gclid: Some("gclid-cmd-sync".to_owned()),
        gbraid: None,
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
        &format!("{}gclid-cmd-sync", GoogleAdsConversions::CACHE_PREFIX),
        &entry,
        1.day(),
    )
    .await?;
    cache::put(
        GoogleAdsConversions::DIRTY_SET_KEY,
        &vec!["gclid-cmd-sync".to_owned()],
        1.day(),
    )
    .await?;

    app.command("ad-conversions:sync")
        .await
        .assert_successful()
        .assert_error_output_contains("Sync complete.");

    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    assert!(store.find_by_click_id("gclid-cmd-sync").await?.is_some());

    Ok(())
}

#[laravel::test(app = app_configured)]
async fn upload_command_supports_dry_run_and_force(app: Application) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let mut lead = Lead::new();
    lead.gclid = Some("gclid-cmd-upload".to_owned());
    lead.conversions = Some(vec![ConversionRecord {
        event: "Quote".to_owned(),
        timestamp: Timestamp::from(laravel::now()).as_second(),
        value: Some(10.0),
        currency: "USD".to_owned(),
        status: ConversionStatus::Pending,
        gclid: Some("gclid-cmd-upload".to_owned()),
        gbraid: None,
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
    }]);
    store.save(&mut lead).await?;

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            "https://datamanager.googleapis.com/v1/events:ingest",
            json!({ "requestId": "dm-dry" }),
        );

    app.command("ad-conversions:upload --dry-run --force")
        .await
        .assert_successful()
        .assert_error_output_contains("DRY-RUN mode")
        .assert_error_output_contains("Processed 1 conversion(s).");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn test_connection_command_fails_when_customer_id_missing(app: Application) {
    app.command("google-ads:test-connection")
        .await
        .assert_failed()
        .assert_error_output_contains("Google Ads Customer ID is not set");
}

#[laravel::test(app = app_configured)]
async fn requeue_command_resets_failed_and_supports_dry_run(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let mut lead = Lead::new();
    lead.gclid = Some("gclid-requeue-1".to_owned());
    lead.conversions = Some(vec![ConversionRecord {
        event: "Quote".to_owned(),
        timestamp: 1_700_000_000,
        value: Some(10.0),
        currency: "USD".to_owned(),
        status: ConversionStatus::Failed,
        gclid: Some("gclid-requeue-1".to_owned()),
        gbraid: None,
        wbraid: None,
        order_id: None,
        identifier_only: false,
        consent: None,
        user_identifiers: None,
        retry_count: Some(2),
        error: Some("err".to_owned()),
        uploaded_at: None,
        failed_at: Some(1_700_000_100),
        rejected_at: None,
    }]);
    store.save(&mut lead).await?;

    app.command("ad-conversions:requeue --dry-run")
        .await
        .assert_successful()
        .assert_error_output_contains("Dry run: 1 conversion(s) across 1 lead(s)");

    // Still failed after dry run
    assert_eq!(
        store
            .find_by_click_id("gclid-requeue-1")
            .await?
            .unwrap()
            .conversions_slice()[0]
            .status,
        ConversionStatus::Failed
    );

    app.command("ad-conversions:requeue")
        .await
        .assert_successful()
        .assert_error_output_contains("Reset 1 conversion(s) across 1 lead(s) back to pending.");

    let updated = store.find_by_click_id("gclid-requeue-1").await?.unwrap();
    assert_eq!(
        updated.conversions_slice()[0].status,
        ConversionStatus::Pending
    );
    assert_eq!(updated.conversions_slice()[0].retry_count, None);
    assert_eq!(updated.conversions_slice()[0].error, None);

    Ok(())
}

#[laravel::test(app = app_configured)]
async fn diagnose_command_reports_healthy_and_detects_issues(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let mut lead = Lead::new();
    lead.gclid = Some("0AAAAA-misfiled".to_owned());
    store.save(&mut lead).await?;

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            "https://googleads.googleapis.com/v23/customers/1234567890/googleAds:search",
            json!({ "results": [] }),
        );

    app.command("ad-conversions:diagnose --days=30")
        .await
        .assert_failed()
        .assert_error_output_contains("gbraid/wbraid stored in the gclid column");

    Ok(())
}

#[laravel::test(app = common::create)]
async fn install_command_runs_non_interactively(app: Application) {
    app.command("google-ads:install")
        .await
        .assert_successful()
        .assert_error_output_contains("Installing Google Ads Offline Conversions package")
        .assert_error_output_contains("GOOGLE_ADS_CUSTOMER_ID is missing");
}

#[laravel::test(app = app_configured)]
async fn upload_pending_conversions_job_syncs_and_uploads(app: Application) -> laravel::Result<()> {
    let tracker = app.resolve::<GoogleAdsConversions>().await;
    let store = app.resolve::<Arc<dyn LeadStore>>().await;

    let ts = Timestamp::from(laravel::now()).as_second() - 8 * 3600;
    tracker
        .record(
            laravel_google_ads_conversions::RecordConversion::new("Quote")
                .gclid("gclid-job-1")
                .conversion_timestamp(ts),
        )
        .await?;

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            "https://datamanager.googleapis.com/v1/events:ingest",
            json!({ "requestId": "dm-job" }),
        );

    UploadPendingConversions.dispatch().await?;

    let lead = store
        .find_by_click_id("gclid-job-1")
        .await?
        .expect("synced by job");
    assert_eq!(
        lead.conversions_slice()[0].status,
        ConversionStatus::Uploaded
    );

    Ok(())
}

fn make_record(event: &str, status: ConversionStatus) -> ConversionRecord {
    ConversionRecord {
        event: event.to_owned(),
        timestamp: Timestamp::from(laravel::now()).as_second(),
        value: None,
        currency: "USD".to_owned(),
        status,
        gclid: None,
        gbraid: None,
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
    }
}

#[laravel::test(app = common::create)]
async fn prune_command_deletes_expired_leads_and_respects_prune_pending(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;

    let mut uploaded = Lead::new();
    uploaded.gclid = Some("gclid-prune-uploaded".to_owned());
    uploaded.conversions = Some(vec![make_record("Quote", ConversionStatus::Uploaded)]);
    store.save(&mut uploaded).await?;

    let mut pending = Lead::new();
    pending.gclid = Some("gclid-prune-pending".to_owned());
    pending.conversions = Some(vec![make_record("Quote", ConversionStatus::Pending)]);
    store.save(&mut pending).await?;

    app.travel(95.days());

    app.command("ad-conversions:prune")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 1 expired lead(s).");

    assert!(
        store
            .find_by_click_id("gclid-prune-uploaded")
            .await?
            .is_none()
    );
    assert!(
        store
            .find_by_click_id("gclid-prune-pending")
            .await?
            .is_some()
    );

    app.command("ad-conversions:prune --prune-pending")
        .await
        .assert_successful()
        .assert_error_output_contains("Pruned 1 expired lead(s).");

    assert!(
        store
            .find_by_click_id("gclid-prune-pending")
            .await?
            .is_none()
    );

    Ok(())
}
