use std::collections::HashMap;

use laravel::cookie::Cookie;
use laravel::http::{Middleware, Next, Request, Response};
use laravel::time::ToSpan;
use uuid::Uuid;

use crate::config::GoogleAdsConversionsConfig;
use crate::dto::TrackingData;
use crate::support::ConsentManager;
use crate::tracker::GoogleAdsConversions;

/// Captures `gclid`, `gbraid`, `wbraid`, and configured UTM/Google query parameters
/// on landing requests, respects GDPR/ePrivacy cookie consent gates, and buffers
/// visitor tracking data in cache for the next `sync_to_database()` pass.
#[derive(Debug, Clone, Default)]
pub struct CaptureGclid;

impl CaptureGclid {
    /// Upper bound for any captured identifier or tracking parameter.
    pub const MAX_CLICK_ID_LENGTH: usize = 255;

    fn scalar_query(query_str: Option<&str>, key: &str) -> Option<String> {
        let query = query_str?;
        let mut last_match: Option<String> = None;

        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            if k == key {
                let trimmed = v.trim();
                if trimmed.is_empty() || trimmed.chars().count() > Self::MAX_CLICK_ID_LENGTH {
                    last_match = None;
                } else {
                    last_match = Some(trimmed.to_owned());
                }
            }
        }

        last_match
    }

    fn scalar_cookie(request: &Request, key: &str) -> Option<String> {
        let val = request.cookie(key)?;
        let trimmed = val.trim();
        if trimmed.is_empty() || trimmed.chars().count() > Self::MAX_CLICK_ID_LENGTH {
            return None;
        }
        Some(trimmed.to_owned())
    }

    fn make_cookie(name: &str, value: &str, cfg: &GoogleAdsConversionsConfig) -> Cookie {
        let lifetime = i64::try_from(cfg.cookies.lifetime_minutes).unwrap_or(60 * 24 * 90);
        let mut cookie = Cookie::new(name.to_owned(), value.to_owned())
            .max_age(lifetime.minutes())
            .path("/")
            .secure(cfg.cookies.secure)
            .http_only(cfg.cookies.http_only)
            .same_site(cfg.cookies.same_site.into());

        if let Some(ref domain) = cfg.cookies.domain
            && !domain.is_empty()
        {
            cookie = cookie.domain(domain.clone());
        }

        cookie
    }
}

impl Middleware for CaptureGclid {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let cfg = laravel::config()
            .get::<GoogleAdsConversionsConfig>()
            .cloned()
            .unwrap_or_default();
        let tracker = laravel::resolve::<GoogleAdsConversions>().await?;
        let consent_manager = laravel::resolve::<ConsentManager>().await?;

        let query_str = request.uri().query();
        let gclid = Self::scalar_query(query_str, "gclid");
        let gbraid = Self::scalar_query(query_str, "gbraid");
        let wbraid = Self::scalar_query(query_str, "wbraid");

        let mut view_gclid = gclid.clone();
        let mut view_gbraid = gbraid.clone();
        let mut view_wbraid = wbraid.clone();

        let primary_click_id = gclid
            .as_deref()
            .or(gbraid.as_deref())
            .or(wbraid.as_deref())
            .map(str::to_owned);

        let has_cookie_consent = consent_manager.has_cookie_consent(&request);
        let mut queued_cookies: Vec<Cookie> = Vec::new();

        let visitor_cookie_name = &cfg.cookies.visitor_id;
        let visitor_id = if let Some(existing) = Self::scalar_cookie(&request, visitor_cookie_name)
        {
            existing
        } else {
            let fresh = Uuid::new_v4().to_string();
            if has_cookie_consent {
                queued_cookies.push(Self::make_cookie(visitor_cookie_name, &fresh, &cfg));
            }
            fresh
        };

        if let Some(ref primary) = primary_click_id {
            if let Some(ref val) = gclid {
                if let Ok(session) = request.session() {
                    session.put(&cfg.session_keys.gclid, val);
                }
                if has_cookie_consent {
                    queued_cookies.push(Self::make_cookie(&cfg.cookies.gclid, val, &cfg));
                }
            }

            if let Some(ref val) = gbraid {
                if let Ok(session) = request.session() {
                    session.put(&cfg.session_keys.gbraid, val);
                }
                if has_cookie_consent {
                    queued_cookies.push(Self::make_cookie(&cfg.cookies.gbraid, val, &cfg));
                }
            }

            if let Some(ref val) = wbraid {
                if let Ok(session) = request.session() {
                    session.put(&cfg.session_keys.wbraid, val);
                }
                if has_cookie_consent {
                    queued_cookies.push(Self::make_cookie(&cfg.cookies.wbraid, val, &cfg));
                }
            }

            let mut tracked_parameters = HashMap::new();
            for param in &cfg.tracked_query_parameters {
                tracked_parameters.insert(param.clone(), Self::scalar_query(query_str, param));
            }

            let source = Self::scalar_query(query_str, "utm_source")
                .unwrap_or_else(|| "google_ads".to_owned());

            let tracking_data = TrackingData {
                visitor_id,
                landing_page: Some(request.path().to_owned()),
                source: Some(source),
                gclid,
                gbraid,
                wbraid,
                tracked_parameters,
            };

            tracker.buffer_lead_data(primary, &tracking_data).await?;
        }

        if view_gclid.is_none() || view_gbraid.is_none() || view_wbraid.is_none() {
            let (resolved_gclid, resolved_gbraid, resolved_wbraid) =
                tracker.resolve_all_identifiers(&request).await;
            view_gclid = view_gclid.or(resolved_gclid);
            view_gbraid = view_gbraid.or(resolved_gbraid);
            view_wbraid = view_wbraid.or(resolved_wbraid);
        }

        laravel::view::share(
            "google_ads_identifiers",
            serde_json::json!({
                "gclid": view_gclid,
                "gbraid": view_gbraid,
                "wbraid": view_wbraid,
            }),
        );

        let mut response = next.run(request).await;
        for cookie in queued_cookies {
            response = response.with_cookie(cookie);
        }

        Ok(response)
    }
}
