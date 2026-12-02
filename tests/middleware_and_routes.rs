mod common;

use laravel::cache;
use laravel::testing::prelude::*;
use laravel_google_ads_conversions::{
    ConsentManager, CookieConsentStrategy, GoogleAdsConversions, TrackingData,
};
use serde_json::json;

fn app_consent_never() -> Application {
    common::configure_with(|cfg| {
        cfg.privacy.cookie_consent = CookieConsentStrategy::Never;
    })
    .create()
}

fn app_consent_auto() -> Application {
    common::configure_with(|cfg| {
        cfg.privacy.cookie_consent = CookieConsentStrategy::Auto;
        cfg.privacy.consent_cookie_names = vec!["cookie_consent_marketing".to_owned()];
    })
    .create()
}

#[laravel::test(app = common::create)]
async fn capture_gclid_middleware_captures_query_params_sets_cookies_and_buffers(app: Application) {
    let res = app
        .get("/landing?gclid=gclid-mid-123&utm_source=google&utm_campaign=spring")
        .await;
    res.assert_ok()
        .assert_cookie("google_ads_gclid", "gclid-mid-123")
        .assert_cookie_present("google_ads_visitor_id");

    let key = format!("{}gclid-mid-123", GoogleAdsConversions::LEAD_DATA_PREFIX);
    let buffered = cache::get::<TrackingData>(&key).await.unwrap();
    let data = buffered.expect("lead data should be buffered in cache");
    assert_eq!(data.gclid.as_deref(), Some("gclid-mid-123"));
    assert_eq!(data.source.as_deref(), Some("google"));
    assert_eq!(
        data.tracked_parameters
            .get("utm_campaign")
            .and_then(|v| v.as_deref()),
        Some("spring")
    );
}

#[laravel::test(app = common::create)]
async fn capture_gclid_middleware_discards_oversized_and_array_query_inputs(app: Application) {
    let too_long = "x".repeat(256);
    app.get(format!("/landing?gclid={too_long}"))
        .await
        .assert_ok()
        .assert_cookie_missing("google_ads_gclid");

    app.get("/landing?gclid[]=arrayval")
        .await
        .assert_ok()
        .assert_cookie_missing("google_ads_gclid");
}

#[laravel::test(app = app_consent_never)]
async fn capture_gclid_respects_never_cookie_consent(app: Application) {
    app.get("/landing?gclid=gclid-never-1")
        .await
        .assert_ok()
        .assert_cookie_missing("google_ads_gclid")
        .assert_cookie_missing("google_ads_visitor_id");
}

#[laravel::test(app = app_consent_auto)]
async fn capture_gclid_respects_auto_cookie_consent_and_json_cmp_cookies(app: Application) {
    app.get("/landing?gclid=gclid-auto-no-cookie")
        .await
        .assert_ok()
        .assert_cookie_missing("google_ads_gclid");

    app.get("/landing?gclid=gclid-auto-with-cookie")
        .cookie("cookie_consent_marketing", "true")
        .await
        .assert_ok()
        .assert_cookie("google_ads_gclid", "gclid-auto-with-cookie");

    app.get("/landing?gclid=gclid-auto-json")
        .cookie("cookie_consent_marketing", r#"{"marketing":true}"#)
        .await
        .assert_ok()
        .assert_cookie("google_ads_gclid", "gclid-auto-json");
}

#[laravel::test(app = app_consent_auto)]
async fn consent_manager_supports_custom_resolver(app: Application) {
    let consent = app.resolve::<ConsentManager>().await;
    consent.determine_cookie_consent_using(|req| {
        req.uri()
            .query()
            .is_some_and(|q| q.contains("user_has_opted_in=1"))
    });

    app.get("/landing?gclid=custom-1")
        .await
        .assert_ok()
        .assert_cookie_missing("google_ads_gclid");

    app.get("/landing?gclid=custom-2&user_has_opted_in=1")
        .await
        .assert_ok()
        .assert_cookie("google_ads_gclid", "custom-2");
}

#[laravel::test(app = common::create)]
async fn track_conversion_endpoint_records_direct_and_cookie_identifiers(app: Application) {
    app.post("/api/google-ads/track-conversion")
        .json(json!({
            "event": "Quote Submitted",
            "value": 150.5,
            "currency": "USD",
            "gclid": "direct-gclid-12345"
        }))
        .await
        .assert_ok()
        .assert_json(json!({ "success": true }));

    app.post("/api/google-ads/track-conversion")
        .json(json!({
            "event": "App Install Form",
            "gbraid": "0AAAAAgbraid123"
        }))
        .await
        .assert_ok()
        .assert_json(json!({ "success": true }));

    app.post("/api/google-ads/track-conversion")
        .cookie("google_ads_wbraid", "0AAAAAwbraid999")
        .json(json!({
            "event": "Page Navigation: /contact",
            "value": 1,
            "currency": "USD"
        }))
        .await
        .assert_ok()
        .assert_json(json!({ "success": true }));

    // Missing required `event` returns 422
    app.post("/api/google-ads/track-conversion")
        .json(json!({ "value": 10, "gclid": "x" }))
        .await
        .assert_unprocessable();

    // Unattributed returns success: false
    app.post("/api/google-ads/track-conversion")
        .json(json!({ "event": "Unattributed Event" }))
        .await
        .assert_ok()
        .assert_json(json!({ "success": false }));
}

#[laravel::test(app = common::create)]
async fn click_resolution_uses_cookies_and_persists_across_requests(app: Application) {
    let first = app.get("/landing?gclid=session-gclid-777").await;
    first.assert_ok();

    app.get("/resolve-click")
        .with_cookies_from(&first)
        .await
        .assert_ok()
        .assert_json(json!({
            "gclid": "session-gclid-777",
            "gbraid": null,
            "wbraid": null,
            "click_id": "session-gclid-777",
            "has_attribution": true
        }));
}
