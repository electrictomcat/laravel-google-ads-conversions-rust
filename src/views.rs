use html_escape::encode_double_quoted_attribute as escape_attr;

use crate::config::GoogleAdsConversionsConfig;
use crate::support::{ClickIdentifier, ClickIdentifierKind};

/// Render hidden `<input type="hidden">` fields for `gclid`, `gbraid`, and/or `wbraid`.
#[must_use]
pub fn click_inputs_html(
    gclid: Option<&str>,
    gbraid: Option<&str>,
    wbraid: Option<&str>,
) -> String {
    let mut out = String::new();
    if let Some(val) = gclid.filter(|s| !s.is_empty()) {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"gclid\" value=\"{}\">",
            escape_attr(val)
        ));
    }
    if let Some(val) = gbraid.filter(|s| !s.is_empty()) {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"gbraid\" value=\"{}\">",
            escape_attr(val)
        ));
    }
    if let Some(val) = wbraid.filter(|s| !s.is_empty()) {
        out.push_str(&format!(
            "<input type=\"hidden\" name=\"wbraid\" value=\"{}\">",
            escape_attr(val)
        ));
    }
    out
}

/// Render hidden `<input type="hidden">` from a [`ClickIdentifier`].
#[must_use]
pub fn click_identifier_input_html(identifier: Option<&ClickIdentifier>) -> String {
    match identifier {
        Some(ident) => match ident.kind {
            ClickIdentifierKind::Gclid => click_inputs_html(Some(&ident.value), None, None),
            ClickIdentifierKind::Gbraid => click_inputs_html(None, Some(&ident.value), None),
            ClickIdentifierKind::Wbraid => click_inputs_html(None, None, Some(&ident.value)),
        },
        None => String::new(),
    }
}

/// Render only the `<input type="hidden" name="gclid" ...>` field.
#[must_use]
pub fn gclid_input_html(gclid: Option<&str>) -> String {
    click_inputs_html(gclid, None, None)
}

/// Render the `<script data-navigate-once>` snippet defining `window.trackGoogleAdsConversion(...)`.
#[must_use]
pub fn script_html(config: &GoogleAdsConversionsConfig) -> String {
    let endpoint_json = serde_json::to_string(&config.routes.track_endpoint_path())
        .unwrap_or_else(|_| "\"/api/google-ads/track-conversion\"".to_owned());
    let gclid_cookie =
        serde_json::to_string(&format!("{}=", config.cookies.gclid)).unwrap_or_default();
    let gbraid_cookie =
        serde_json::to_string(&format!("{}=", config.cookies.gbraid)).unwrap_or_default();
    let wbraid_cookie =
        serde_json::to_string(&format!("{}=", config.cookies.wbraid)).unwrap_or_default();

    format!(
        r#"<script data-navigate-once>
(function() {{
    function getClickData() {{
        var cookies = document.cookie.split("; ");
        var gclid = (cookies.find(function(r) {{ return r.startsWith({gclid_cookie}); }}) || "").split("=")[1];
        var gbraid = (cookies.find(function(r) {{ return r.startsWith({gbraid_cookie}); }}) || "").split("=")[1];
        var wbraid = (cookies.find(function(r) {{ return r.startsWith({wbraid_cookie}); }}) || "").split("=")[1];
        return {{ gclid: gclid, gbraid: gbraid, wbraid: wbraid }};
    }}
    window.trackGoogleAdsConversion = function(eventName, value, currency, orderId) {{
        var data = getClickData();
        var endpoint = {endpoint_json};
        var payload = {{
            event: eventName,
            gclid: data.gclid || undefined,
            gbraid: data.gbraid || undefined,
            wbraid: data.wbraid || undefined
        }};
        if (value !== undefined && value !== null) {{
            payload.value = value;
        }}
        if (currency) {{
            payload.currency = currency;
        }}
        if (orderId) {{
            payload.order_id = orderId;
        }}
        var jsonPayload = JSON.stringify(payload);
        if (navigator.sendBeacon) {{
            var blob = new Blob([jsonPayload], {{ type: "application/json" }});
            navigator.sendBeacon(endpoint, blob);
        }} else {{
            fetch(endpoint, {{
                method: "POST",
                headers: {{ "Content-Type": "application/json" }},
                body: jsonPayload,
                keepalive: true
            }}).catch(function() {{}});
        }}
    }};
}})();
</script>"#
    )
}

/// Render the `<script data-navigate-once>` navigation micro-conversion snippet when `has_attribution` is true.
#[must_use]
pub fn navigation_tracking_html(
    has_attribution: bool,
    config: &GoogleAdsConversionsConfig,
) -> String {
    if !has_attribution {
        return String::new();
    }

    let endpoint_json = serde_json::to_string(&config.routes.track_endpoint_path())
        .unwrap_or_else(|_| "\"/api/google-ads/track-conversion\"".to_owned());
    let gclid_cookie =
        serde_json::to_string(&format!("{}=", config.cookies.gclid)).unwrap_or_default();
    let gbraid_cookie =
        serde_json::to_string(&format!("{}=", config.cookies.gbraid)).unwrap_or_default();
    let wbraid_cookie =
        serde_json::to_string(&format!("{}=", config.cookies.wbraid)).unwrap_or_default();

    format!(
        r#"<script data-navigate-once>
(function() {{
    function getClickData() {{
        var cookies = document.cookie.split("; ");
        var gclid = (cookies.find(function(r) {{ return r.startsWith({gclid_cookie}); }}) || "").split("=")[1];
        var gbraid = (cookies.find(function(r) {{ return r.startsWith({gbraid_cookie}); }}) || "").split("=")[1];
        var wbraid = (cookies.find(function(r) {{ return r.startsWith({wbraid_cookie}); }}) || "").split("=")[1];
        return {{ gclid: gclid, gbraid: gbraid, wbraid: wbraid }};
    }}
    function sendNavigationEvent() {{
        var data = getClickData();
        if (!data.gclid && !data.gbraid && !data.wbraid) return;
        var endpoint = {endpoint_json};
        var payload = JSON.stringify({{
            event: "Page Navigation: " + window.location.pathname,
            value: 1,
            currency: "USD",
            gclid: data.gclid || undefined,
            gbraid: data.gbraid || undefined,
            wbraid: data.wbraid || undefined
        }});
        if (navigator.sendBeacon) {{
            var blob = new Blob([payload], {{ type: "application/json" }});
            navigator.sendBeacon(endpoint, blob);
        }} else {{
            fetch(endpoint, {{
                method: "POST",
                headers: {{ "Content-Type": "application/json" }},
                body: payload,
                keepalive: true
            }}).catch(function() {{}});
        }}
    }}
    function onInitialLoad() {{
        var navEntry = performance.getEntriesByType("navigation")[0];
        var isBackForward = navEntry && navEntry.type === "back_forward";
        var isSameSite = document.referrer && new URL(document.referrer).origin === window.location.origin;
        if (isSameSite && !isBackForward) {{
            sendNavigationEvent();
        }}
    }}
    if (document.readyState === "complete") {{
        onInitialLoad();
    }} else {{
        window.addEventListener("load", onInitialLoad);
    }}
    var lastPath = window.location.pathname;
    var onSpaNavigate = function() {{
        if (window.location.pathname !== lastPath) {{
            lastPath = window.location.pathname;
            sendNavigationEvent();
        }}
    }};
    document.addEventListener("livewire:navigated", onSpaNavigate);
    document.addEventListener("turbo:load", onSpaNavigate);
    document.addEventListener("inertia:navigate", onSpaNavigate);
}})();
</script>"#
    )
}

/// Register MiniJinja helper functions (`google_ads_script`, `google_ads_click_inputs`,
/// `google_ads_gclid`, `google_ads_navigation_tracking`).
///
/// For `google_ads_click_inputs`, `google_ads_gclid`, and `google_ads_navigation_tracking`,
/// templates may pass explicit values (`google_ads_click_inputs(gclid, gbraid, wbraid)`) or
/// rely on shared view data (`google_ads_identifiers` auto-shared by `CaptureGclid`, or explicit
/// `google_ads_gclid`, `google_ads_gbraid`, `google_ads_wbraid` context keys).
#[cfg(feature = "minijinja")]
pub fn register_minijinja_helpers(
    environment: &mut minijinja::Environment<'static>,
    config: GoogleAdsConversionsConfig,
) {
    let cfg_script = config.clone();
    environment.add_function("google_ads_script", move || {
        minijinja::Value::from_safe_string(script_html(&cfg_script))
    });

    environment.add_function(
        "google_ads_click_inputs",
        |state: &minijinja::State<'_, '_>,
         gclid: Option<String>,
         gbraid: Option<String>,
         wbraid: Option<String>| {
            let g = gclid.or_else(|| lookup_identifier(state, "gclid"));
            let gb = gbraid.or_else(|| lookup_identifier(state, "gbraid"));
            let wb = wbraid.or_else(|| lookup_identifier(state, "wbraid"));
            minijinja::Value::from_safe_string(click_inputs_html(
                g.as_deref(),
                gb.as_deref(),
                wb.as_deref(),
            ))
        },
    );

    environment.add_function(
        "google_ads_gclid",
        |state: &minijinja::State<'_, '_>, gclid: Option<String>| {
            let g = gclid.or_else(|| lookup_identifier(state, "gclid"));
            minijinja::Value::from_safe_string(gclid_input_html(g.as_deref()))
        },
    );

    let cfg_nav = config;
    environment.add_function(
        "google_ads_navigation_tracking",
        move |state: &minijinja::State<'_, '_>, attributed: Option<bool>| {
            let has_attr = attributed.unwrap_or_else(|| {
                lookup_identifier(state, "gclid").is_some()
                    || lookup_identifier(state, "gbraid").is_some()
                    || lookup_identifier(state, "wbraid").is_some()
            });
            minijinja::Value::from_safe_string(navigation_tracking_html(has_attr, &cfg_nav))
        },
    );
}

#[cfg(feature = "minijinja")]
fn lookup_identifier(state: &minijinja::State<'_, '_>, field: &str) -> Option<String> {
    let direct_key = match field {
        "gclid" => "google_ads_gclid",
        "gbraid" => "google_ads_gbraid",
        "wbraid" => "google_ads_wbraid",
        _ => return None,
    };

    if let Some(val) = state
        .lookup(direct_key)
        .as_ref()
        .and_then(value_to_nonempty_str)
    {
        return Some(val);
    }

    state
        .lookup("google_ads_identifiers")
        .and_then(|map| map.get_attr(field).ok())
        .as_ref()
        .and_then(value_to_nonempty_str)
}

#[cfg(feature = "minijinja")]
fn value_to_nonempty_str(v: &minijinja::Value) -> Option<String> {
    if v.is_undefined() || v.is_none() {
        None
    } else {
        v.as_str().map(str::to_owned).filter(|s| !s.is_empty())
    }
}
