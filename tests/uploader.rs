mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use laravel::event;
use laravel::http::client::{self, Request as HttpClientRequest};
use laravel::mail;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_google_ads_conversions::{
    ConsentInput, ConversionAlertMail, ConversionPayload, ConversionRecord, ConversionRejected,
    ConversionStatus, ConversionUploadFailed, ConversionUploader, ConversionsUploaded, EventConfig,
    GoogleAdsSetup, Lead, LeadStore, UploadApi, UserDataInput,
};
use serde_json::json;

fn app_data_manager() -> Application {
    common::configure_with(|cfg| {
        cfg.upload_api = UploadApi::DataManager;
        cfg.customer_id = "1234567890".to_owned();
        cfg.login_customer_id = Some("9998887777".to_owned());
        cfg.developer_token = Some("dev-token-123".to_owned());
        cfg.client_id = Some("test-client-id".to_owned());
        cfg.client_secret = Some("test-client-secret".to_owned());
        cfg.refresh_token = Some("test-refresh-token".to_owned());
        cfg.enhanced_conversions.enabled = true;
        cfg.events.insert(
            "Purchase".to_owned(),
            EventConfig::Action("customers/1234567890/conversionActions/111222333".to_owned()),
        );
        cfg.events.insert(
            "Quote Form".to_owned(),
            EventConfig::Action("444555666".to_owned()),
        );
    })
    .create()
}

fn app_legacy_ads() -> Application {
    common::configure_with(|cfg| {
        cfg.upload_api = UploadApi::GoogleAds;
        cfg.customer_id = "1234567890".to_owned();
        cfg.developer_token = Some("dev-token-123".to_owned());
        cfg.client_id = Some("test-client-id".to_owned());
        cfg.client_secret = Some("test-client-secret".to_owned());
        cfg.refresh_token = Some("test-refresh-token".to_owned());
        cfg.max_retries = 3;
        cfg.events.insert(
            "Quote Form".to_owned(),
            EventConfig::Action("444555666".to_owned()),
        );
    })
    .create()
}

fn app_alerts() -> Application {
    common::configure_with(|cfg| {
        cfg.upload_api = UploadApi::DataManager;
        cfg.customer_id = "1234567890".to_owned();
        cfg.client_id = Some("cid".to_owned());
        cfg.client_secret = Some("csec".to_owned());
        cfg.refresh_token = Some("rtok".to_owned());
        cfg.max_retries = 1;
        cfg.alerts.webhook_url = Some("https://hooks.slack.com/services/T00/B00/X00".to_owned());
        cfg.alerts.mail_to = Some("dev@example.com".to_owned());
        cfg.alerts.alert_on_rejected = true;
        cfg.events.insert(
            "Quote Form".to_owned(),
            EventConfig::Action("444555666".to_owned()),
        );
    })
    .create()
}

fn pending_conversion(event: &str, timestamp: i64, gclid: Option<&str>) -> ConversionRecord {
    ConversionRecord {
        event: event.to_owned(),
        timestamp,
        value: Some(20.0),
        currency: "USD".to_owned(),
        status: ConversionStatus::Pending,
        gclid: gclid.map(str::to_owned),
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

#[laravel::test(app = app_data_manager)]
async fn uploads_pending_conversions_to_data_manager_with_full_payload_mapping(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;
    let events = event::fake();

    let ts = Timestamp::from(laravel::now()).as_second() - 8 * 3600;
    let mut conv = pending_conversion("Purchase", ts, Some("EAIaIQobChMI-test-gclid"));
    conv.order_id = Some("977".to_owned());
    conv.consent = Some(ConsentInput::detailed(Some("GRANTED"), Some("DENIED")));
    conv.user_identifiers = Some(UserDataInput {
        email: Some("Customer@Example.com".to_owned()),
        phone: Some("+14155552671".to_owned()),
        phone_number: None,
    });

    let mut lead = Lead::new();
    lead.gclid = Some("EAIaIQobChMI-test-gclid".to_owned());
    lead.conversions = Some(vec![conv]);
    store.save(&mut lead).await?;

    let captured_payload: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let captured_clone = Arc::clone(&captured_payload);

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.data-manager-token" }),
        )
        .with(
            ConversionUploader::DATA_MANAGER_INGEST_ENDPOINT,
            move |req: &HttpClientRequest| {
                assert!(req.has_header("authorization", "Bearer ya29.data-manager-token"));
                let body: serde_json::Value = req.json().expect("json payload");
                *captured_clone.lock().unwrap() = Some(body);
                json!({ "requestId": "dm-req-123" })
            },
        );

    let count = uploader
        .upload_pending_conversions(Some(0), Some(false))
        .await?;
    assert_eq!(count, 1);
    events.assert_dispatched::<ConversionsUploaded>();

    let payload = captured_payload.lock().unwrap().clone().expect("captured");
    assert_eq!(payload["validateOnly"], false);
    assert_eq!(payload["encoding"], "HEX");
    assert_eq!(payload["destinations"][0]["reference"], "dest_1");
    assert_eq!(
        payload["destinations"][0]["operatingAccount"]["accountId"],
        "1234567890"
    );
    assert_eq!(
        payload["destinations"][0]["loginAccount"]["accountId"],
        "9998887777"
    );
    assert_eq!(
        payload["destinations"][0]["productDestinationId"],
        "111222333"
    );

    let ev = &payload["events"][0];
    assert_eq!(ev["adIdentifiers"]["gclid"], "EAIaIQobChMI-test-gclid");
    assert_eq!(ev["conversionValue"], 20.0);
    assert_eq!(ev["currency"], "USD");
    assert_eq!(ev["transactionId"], "977");
    assert_eq!(ev["consent"]["adUserData"], "CONSENT_GRANTED");
    assert_eq!(ev["consent"]["adPersonalization"], "CONSENT_DENIED");
    assert_eq!(
        ev["userData"]["userIdentifiers"].as_array().unwrap().len(),
        2
    );

    let refreshed = store
        .find_by_click_id("EAIaIQobChMI-test-gclid")
        .await?
        .expect("lead");
    assert_eq!(
        refreshed.conversions_slice()[0].status,
        ConversionStatus::Uploaded
    );
    assert!(refreshed.conversions_slice()[0].uploaded_at.is_some());

    Ok(())
}

#[laravel::test(app = app_data_manager)]
async fn data_manager_fast_fail_isolates_violating_event_and_retries_valid_subset(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;
    let ts = Timestamp::from(laravel::now()).as_second() - 8 * 3600;

    let mut good_lead = Lead::new();
    good_lead.gclid = Some("gclid-good".to_owned());
    good_lead.conversions = Some(vec![pending_conversion("Purchase", ts, Some("gclid-good"))]);
    store.save(&mut good_lead).await?;

    let mut bad_lead = Lead::new();
    bad_lead.gclid = Some("gclid-bad".to_owned());
    bad_lead.conversions = Some(vec![pending_conversion("Purchase", ts, Some("gclid-bad"))]);
    store.save(&mut bad_lead).await?;

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            ConversionUploader::DATA_MANAGER_INGEST_ENDPOINT,
            client::sequence()
                .push(client::response().status(400).json(json!({
                    "error": {
                        "code": 400,
                        "message": "There was a problem with the request.",
                        "status": "INVALID_ARGUMENT",
                        "details": [{
                            "fieldViolations": [{
                                "field": "events.events[1].ad_identifiers.gclid",
                                "description": "The gclid could not be decoded.",
                                "reason": "INVALID_FORMAT"
                            }]
                        }]
                    }
                })))
                .push(json!({ "requestId": "dm-retry-ok" })),
        );

    let count = uploader
        .upload_pending_conversions(Some(0), Some(false))
        .await?;
    assert_eq!(count, 1);

    let good = store.find_by_click_id("gclid-good").await?.unwrap();
    let bad = store.find_by_click_id("gclid-bad").await?.unwrap();
    assert_eq!(
        good.conversions_slice()[0].status,
        ConversionStatus::Uploaded
    );
    assert_eq!(bad.conversions_slice()[0].status, ConversionStatus::Failed);
    assert!(
        bad.conversions_slice()[0]
            .error
            .as_deref()
            .unwrap()
            .contains("The gclid could not be decoded.")
    );

    Ok(())
}

#[laravel::test(app = app_data_manager)]
async fn validate_only_leaves_pending_conversions_untouched(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;
    let ts = Timestamp::from(laravel::now()).as_second() - 8 * 3600;

    let mut lead = Lead::new();
    lead.gclid = Some("gclid-dry-run".to_owned());
    lead.conversions = Some(vec![pending_conversion(
        "Purchase",
        ts,
        Some("gclid-dry-run"),
    )]);
    store.save(&mut lead).await?;

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            ConversionUploader::DATA_MANAGER_INGEST_ENDPOINT,
            json!({ "requestId": "dm-dry" }),
        );

    let count = uploader
        .upload_pending_conversions(Some(0), Some(true))
        .await?;
    assert_eq!(count, 1);

    let reloaded = store.find_by_click_id("gclid-dry-run").await?.unwrap();
    assert_eq!(
        reloaded.conversions_slice()[0].status,
        ConversionStatus::Pending
    );

    Ok(())
}

#[laravel::test(app = app_data_manager)]
async fn autocorrects_braid_in_gclid_and_omits_user_identifiers_with_braids(
    app: Application,
) -> laravel::Result<()> {
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;
    let ts = Timestamp::from(laravel::now()).as_second() - 8 * 3600;

    let mut conv = pending_conversion("Purchase", ts, Some("0AAAAA-misfiled-braid"));
    conv.user_identifiers = Some(UserDataInput {
        email: Some("user@example.com".to_owned()),
        phone: None,
        phone_number: None,
    });

    let mut lead = Lead::new();
    lead.gclid = Some("0AAAAA-misfiled-braid".to_owned());
    lead.conversions = Some(vec![conv]);
    store.save(&mut lead).await?;

    let captured: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let cap_clone = Arc::clone(&captured);

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            ConversionUploader::DATA_MANAGER_INGEST_ENDPOINT,
            move |req: &HttpClientRequest| {
                *cap_clone.lock().unwrap() = Some(req.json().unwrap());
                json!({ "requestId": "dm-ok" })
            },
        );

    let count = uploader
        .upload_pending_conversions(Some(0), Some(false))
        .await?;
    assert_eq!(count, 1);

    let payload = captured.lock().unwrap().clone().unwrap();
    let ev = &payload["events"][0];
    assert_eq!(ev["adIdentifiers"]["gbraid"], "0AAAAA-misfiled-braid");
    assert!(ev["adIdentifiers"].get("gclid").is_none());
    assert!(ev.get("userData").is_none());

    Ok(())
}

#[laravel::test(app = app_legacy_ads)]
async fn legacy_google_ads_api_retries_and_rejects_after_max_retries(
    app: Application,
) -> laravel::Result<()> {
    let events = event::fake();
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;

    let ts = Timestamp::from(laravel::now()).as_second() - 48 * 3600;
    let mut lead = Lead::new();
    lead.gclid = Some("gclid-retry-legacy".to_owned());
    lead.conversions = Some(vec![pending_conversion(
        "Quote Form",
        ts,
        Some("gclid-retry-legacy"),
    )]);
    store.save(&mut lead).await?;

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            "https://googleads.googleapis.com/v23/customers/1234567890:uploadClickConversions",
            json!({
                "partialFailureError": {
                    "code": 3,
                    "message": "partial failure",
                    "details": [{
                        "errors": [{
                            "message": "Temporary error",
                            "location": {
                                "fieldPathElements": [{ "fieldName": "operations", "index": 0 }]
                            }
                        }]
                    }]
                }
            }),
        );

    // Attempt 1 & 2 -> Failed
    assert_eq!(
        uploader
            .upload_pending_conversions(Some(0), Some(false))
            .await?,
        0
    );
    events.assert_dispatched::<ConversionUploadFailed>();
    assert_eq!(
        uploader
            .upload_pending_conversions(Some(0), Some(false))
            .await?,
        0
    );

    // Attempt 3 -> Rejected (max_retries = 3)
    assert_eq!(
        uploader
            .upload_pending_conversions(Some(0), Some(false))
            .await?,
        0
    );
    events.assert_dispatched::<ConversionRejected>();

    let refreshed = store.find_by_click_id("gclid-retry-legacy").await?.unwrap();
    assert_eq!(
        refreshed.conversions_slice()[0].status,
        ConversionStatus::Rejected
    );
    assert_eq!(refreshed.conversions_slice()[0].retry_count, Some(3));

    Ok(())
}

#[laravel::test(app = app_alerts)]
async fn sends_slack_webhook_and_email_alerts_on_permanent_rejection(
    app: Application,
) -> laravel::Result<()> {
    let mail_fake = mail::fake();
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;

    let ts = Timestamp::from(laravel::now()).as_second() - 24 * 3600;
    let mut lead = Lead::new();
    lead.gclid = Some("gclid-alert-1".to_owned());
    lead.conversions = Some(vec![pending_conversion(
        "Quote Form",
        ts,
        Some("gclid-alert-1"),
    )]);
    store.save(&mut lead).await?;

    let webhook_sent = Arc::new(Mutex::new(false));
    let webhook_flag = Arc::clone(&webhook_sent);

    let _http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            "https://hooks.slack.com/*",
            move |req: &HttpClientRequest| {
                let body: serde_json::Value = req.json().unwrap();
                assert!(body["text"].as_str().unwrap().contains("gclid-alert-1"));
                *webhook_flag.lock().unwrap() = true;
                200
            },
        );

    uploader.set_stub_sender(Some(Arc::new(|_, _| {
        let mut map = HashMap::new();
        map.insert(0, "Customer not found".to_owned());
        Ok(map)
    })));

    uploader
        .upload_pending_conversions(Some(0), Some(false))
        .await?;

    assert!(*webhook_sent.lock().unwrap());
    mail_fake.assert_sent_where::<ConversionAlertMail>(|sent| {
        sent.mailable().alert_type == "rejected"
            && sent.mailable().click_id == "gclid-alert-1"
            && sent.mailable().error_message == "Customer not found"
            && sent.has_to("dev@example.com")
    });

    Ok(())
}

#[laravel::test(app = app_data_manager)]
async fn rejects_conversions_older_than_90_days(app: Application) -> laravel::Result<()> {
    let events = event::fake();
    let store = app.resolve::<Arc<dyn LeadStore>>().await;
    let uploader = app.resolve::<ConversionUploader>().await;

    let ts = Timestamp::from(laravel::now()).as_second() - 91 * 86_400;
    let mut lead = Lead::new();
    lead.gclid = Some("gclid-stale-91".to_owned());
    lead.conversions = Some(vec![pending_conversion(
        "Quote Form",
        ts,
        Some("gclid-stale-91"),
    )]);
    store.save(&mut lead).await?;

    let count = uploader
        .upload_pending_conversions(Some(0), Some(false))
        .await?;
    assert_eq!(count, 0);
    events.assert_dispatched::<ConversionRejected>();

    let refreshed = store.find_by_click_id("gclid-stale-91").await?.unwrap();
    assert_eq!(
        refreshed.conversions_slice()[0].status,
        ConversionStatus::Rejected
    );
    assert!(
        refreshed.conversions_slice()[0]
            .error
            .as_deref()
            .unwrap()
            .contains("older than 90 days")
    );

    Ok(())
}

#[laravel::test(app = app_data_manager)]
async fn probe_account_diagnostics_action_caching_and_upload_payloads(
    app: Application,
) -> laravel::Result<()> {
    let uploader = app.resolve::<ConversionUploader>().await;

    let http = client::fake()
        .with(
            GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT,
            json!({ "access_token": "ya29.tok" }),
        )
        .with(
            "https://googleads.googleapis.com/v23/customers/1234567890/googleAds:search",
            |req: &HttpClientRequest| {
                let body: serde_json::Value = req.json().unwrap();
                let query = body["query"].as_str().unwrap_or("");
                if query.contains("FROM customer") {
                    json!({
                        "results": [{
                            "customer": {
                                "descriptiveName": "Acme Ads",
                                "currencyCode": "USD",
                                "timeZone": "America/Los_Angeles"
                            }
                        }]
                    })
                } else if query.contains("offline_conversion_upload_client_summary") {
                    json!({
                        "results": [{
                            "offlineConversionUploadClientSummary": {
                                "status": "EXCELLENT",
                                "totalEventCount": "10",
                                "successfulEventCount": "10",
                                "lastUploadDateTime": "2026-06-15 10:00:00"
                            }
                        }]
                    })
                } else {
                    json!({
                        "results": [{
                            "conversionAction": {
                                "resourceName": "customers/1234567890/conversionActions/777888"
                            }
                        }]
                    })
                }
            },
        )
        .with(
            ConversionUploader::DATA_MANAGER_INGEST_ENDPOINT,
            json!({ "requestId": "dm-direct" }),
        );

    let probe = uploader.probe_account().await;
    assert!(probe.success);
    assert_eq!(probe.descriptive_name.as_deref(), Some("Acme Ads"));

    let diag = uploader.upload_diagnostics().await;
    assert!(diag.ok);
    assert_eq!(diag.rows[0].status, "EXCELLENT");
    assert_eq!(diag.rows[0].successful_count, 10);

    // Resolve action by name (first hits GAQL, second hits 7-day cache)
    let r1 = uploader.resolve_action_resource_name("My Action").await;
    let r2 = uploader.resolve_action_resource_name("My Action").await;
    assert_eq!(
        r1.as_deref(),
        Some("customers/1234567890/conversionActions/777888")
    );
    assert_eq!(r1, r2);

    let mut payload = ConversionPayload::new("Purchase");
    payload.value = Some(42.0);
    payload.gclid = Some("gclid-direct-payload".to_owned());
    let upload_res = uploader.upload_payloads(&[payload], false).await;
    assert_eq!(upload_res.count, 1);
    assert!(upload_res.errors.is_empty());

    let _ = http;
    Ok(())
}
