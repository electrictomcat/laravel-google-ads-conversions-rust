mod common;

use laravel::testing::prelude::*;
use laravel_google_ads_conversions::views::{
    click_inputs_html, gclid_input_html, navigation_tracking_html, script_html,
};
use laravel_google_ads_conversions::{
    GoogleAdsConversions, GoogleAdsConversionsConfig, RecordConversion,
};

#[test]
fn html_helpers_render_expected_inputs_and_scripts() {
    let cfg = GoogleAdsConversionsConfig::default();

    let gclid_only = gclid_input_html(Some("gclid-\"123"));
    assert_eq!(
        gclid_only,
        "<input type=\"hidden\" name=\"gclid\" value=\"gclid-&quot;123\">"
    );

    let all_inputs = click_inputs_html(Some("g1"), Some("gb1"), Some("wb1"));
    assert!(all_inputs.contains("name=\"gclid\" value=\"g1\""));
    assert!(all_inputs.contains("name=\"gbraid\" value=\"gb1\""));
    assert!(all_inputs.contains("name=\"wbraid\" value=\"wb1\""));

    let script = script_html(&cfg);
    assert!(script.contains("<script data-navigate-once>"));
    assert!(script.contains("window.trackGoogleAdsConversion"));
    assert!(script.contains("/api/google-ads/track-conversion"));
    assert!(script.contains("navigator.sendBeacon"));

    assert_eq!(navigation_tracking_html(false, &cfg), "");

    let nav = navigation_tracking_html(true, &cfg);
    assert!(nav.contains("<script data-navigate-once>"));
    assert!(nav.contains("sendNavigationEvent"));
    assert!(nav.contains("Page Navigation: "));
    assert!(nav.contains("inertia:navigate"));
}

#[cfg(feature = "minijinja")]
#[test]
fn minijinja_helpers_register_and_render_safe_html() {
    let mut env = minijinja::Environment::new();
    laravel_google_ads_conversions::views::register_minijinja_helpers(
        &mut env,
        GoogleAdsConversionsConfig::default(),
    );

    let tmpl = env
        .template_from_str(
            "{{ google_ads_click_inputs() }}{{ google_ads_script() }}{{ google_ads_navigation_tracking() }}",
        )
        .unwrap();

    let rendered = tmpl
        .render(minijinja::context! {
            google_ads_gclid => "mj-gclid-1",
            google_ads_gbraid => "mj-gbraid-2",
        })
        .unwrap();

    assert!(rendered.contains("<input type=\"hidden\" name=\"gclid\" value=\"mj-gclid-1\">"));
    assert!(rendered.contains("<input type=\"hidden\" name=\"gbraid\" value=\"mj-gbraid-2\">"));
    assert!(rendered.contains("window.trackGoogleAdsConversion"));
    assert!(rendered.contains("sendNavigationEvent"));
}

#[cfg(feature = "minijinja")]
#[tokio::test]
async fn capture_gclid_auto_shares_identifiers_with_minijinja_views() {
    let dir = std::env::temp_dir().join(format!("ads-view-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("form.html"),
        "<form>{{ google_ads_gclid() }}{{ google_ads_click_inputs() }}</form>{{ google_ads_navigation_tracking() }}{{ google_ads_script() }}",
    )
    .unwrap();

    let views_dir = dir.clone();
    let app = common::configure()
        .with_views(move |views, _| {
            views.namespace("test_ads", views_dir);
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/view-form", async || laravel::view("test_ads::form", ()));
            });
        })
        .create();

    // Unattributed request: no inputs, no navigation tracking, script still present.
    let unattributed = app.get("/view-form").await;
    unattributed.assert_ok();
    unattributed.assert_dont_see("name=\"gclid\"");
    unattributed.assert_dont_see("sendNavigationEvent");
    unattributed.assert_see("window.trackGoogleAdsConversion");

    // Attributed request via query string: auto-shared without manual controller data.
    let attributed = app.get("/view-form?gclid=auto-view-gclid-99").await;
    attributed.assert_ok();
    attributed.assert_see("<input type=\"hidden\" name=\"gclid\" value=\"auto-view-gclid-99\">");
    attributed.assert_see("sendNavigationEvent");

    // Subsequent request carrying cookie: still auto-shared.
    let followup = app.get("/view-form").with_cookies_from(&attributed).await;
    followup.assert_ok();
    followup.assert_see("<input type=\"hidden\" name=\"gclid\" value=\"auto-view-gclid-99\">");
    followup.assert_see("sendNavigationEvent");

    let _ = std::fs::remove_dir_all(&dir);
}

#[laravel::test(app = common::create)]
async fn fake_tracker_records_and_asserts_conversions(app: Application) -> laravel::Result<()> {
    let ads = app.swap(GoogleAdsConversions::fake());

    ads.assert_nothing_recorded();

    ads.record(
        RecordConversion::new("Demo Booked")
            .value(250.0)
            .currency("USD"),
    )
    .await?;

    ads.assert_recorded("Demo Booked", Some(250.0));
    ads.assert_recorded_where(|entry| {
        entry.event == "Demo Booked" && entry.gclid.as_deref() == Some("fake-gclid-12345")
    });
    ads.assert_not_recorded("Other Event");
    ads.assert_recorded_count(1);

    Ok(())
}
