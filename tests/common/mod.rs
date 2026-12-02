#![allow(dead_code)]

use std::sync::Arc;

use laravel::Application;
use laravel::cookie::EncryptCookies;
use laravel::foundation::ApplicationBuilder;
use laravel::http::Request;
use laravel::prelude::*;
use laravel_google_ads_conversions::{
    CaptureGclid, GoogleAdsConversions, GoogleAdsConversionsConfig,
    GoogleAdsConversionsServiceProvider,
};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("CACHE_STORE", "memory"),
            ("SESSION_DRIVER", "memory"),
            ("QUEUE_CONNECTION", "sync"),
            ("MAIL_MAILER", "log"),
        ])
        .refresh_database()
        .with_providers(|providers| {
            providers.add(GoogleAdsConversionsServiceProvider);
        })
        .with_middleware(|middleware, _| {
            middleware.replace(EncryptCookies::except(
                GoogleAdsConversions::default_cookie_names(),
            ));
            middleware.web(|web| {
                web.append(CaptureGclid);
            });
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/landing", async || "ok");
                route.get("/resolve-click", async |request: Request| {
                    let tracker = laravel::resolve::<GoogleAdsConversions>().await?;
                    let gclid = tracker.gclid(&request).await;
                    let gbraid = tracker.gbraid(&request).await;
                    let wbraid = tracker.wbraid(&request).await;
                    let click_id = tracker.click_id(&request).await;
                    let has_attr = tracker.has_attribution(&request).await;
                    Ok::<_, laravel::Error>(Json(serde_json::json!({
                        "gclid": gclid,
                        "gbraid": gbraid,
                        "wbraid": wbraid,
                        "click_id": click_id,
                        "has_attribution": has_attr,
                    })))
                });
            });
        })
}

pub fn create() -> Application {
    configure().create()
}

pub fn configure_with(
    mutate: impl Fn(&mut GoogleAdsConversionsConfig) + Send + Sync + 'static,
) -> ApplicationBuilder {
    let cb = Arc::new(mutate);
    configure().with_config(move |config, _| {
        let cfg = config.section_mut::<GoogleAdsConversionsConfig>();
        cb(cfg);
    })
}
