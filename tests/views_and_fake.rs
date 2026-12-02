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
