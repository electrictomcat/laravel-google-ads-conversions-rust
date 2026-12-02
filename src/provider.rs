use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

use crate::config::GoogleAdsConversionsConfig;
use crate::contracts::LeadStore;
use crate::http::track_conversion;
use crate::models::DatabaseLeadStore;
use crate::support::{ConsentManager, EventResolver, GoogleAdsSetup, UserDataHasher};
use crate::tracker::GoogleAdsConversions;
use crate::uploader::ConversionUploader;

/// Service provider integrating Google Ads offline conversion tracking into a Laravel for Rust application.
///
/// Register it in `src/app.rs` with:
///
/// ```no_run
/// use laravel::Application;
/// use laravel_google_ads_conversions::GoogleAdsConversionsServiceProvider;
///
/// Application::configure().with_providers(|providers| {
///     providers.add(GoogleAdsConversionsServiceProvider);
/// });
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct GoogleAdsConversionsServiceProvider;

impl ServiceProvider for GoogleAdsConversionsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(GoogleAdsConversionsConfig::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        app.singleton(|app| async move {
            let cfg = app.config().section::<GoogleAdsConversionsConfig>();
            Ok(EventResolver::from_config(cfg))
        });

        app.singleton(|app| async move {
            let cfg = app.config().section::<GoogleAdsConversionsConfig>();
            Ok(ConsentManager::from_config(cfg))
        });

        app.singleton(|app| async move {
            let cfg = app.config().section::<GoogleAdsConversionsConfig>();
            Ok(UserDataHasher::from_config(cfg))
        });

        app.singleton(|_app| async move { Ok(GoogleAdsSetup) });

        app.singleton(|app| async move {
            let cfg = app.config().section::<GoogleAdsConversionsConfig>();
            let store: Arc<dyn LeadStore> = Arc::new(DatabaseLeadStore::from_config(cfg));
            Ok(store)
        });

        app.singleton(|app| async move {
            let cfg = app.config().section::<GoogleAdsConversionsConfig>().clone();
            let events = (*app.resolve::<EventResolver>().await?).clone();
            let hasher = (*app.resolve::<UserDataHasher>().await?).clone();
            let store = Arc::clone(&*app.resolve::<Arc<dyn LeadStore>>().await?);
            Ok(GoogleAdsConversions::new(cfg, events, hasher, store))
        });

        app.singleton(|app| async move {
            let cfg = app.config().section::<GoogleAdsConversionsConfig>().clone();
            let consent = (*app.resolve::<ConsentManager>().await?).clone();
            let store = Arc::clone(&*app.resolve::<Arc<dyn LeadStore>>().await?);
            Ok(ConversionUploader::new(cfg, consent, store))
        });

        let cfg = app.config().section::<GoogleAdsConversionsConfig>().clone();

        if cfg.routes.enabled {
            let endpoint = cfg.routes.track_endpoint_path();
            if let Some(api_relative) = endpoint.strip_prefix("/api/") {
                let path = format!("/{api_relative}");
                app.routing().api(move |route| {
                    route.post(&path, track_conversion);
                });
            } else {
                app.routing().routes(move |route| {
                    route.post(&endpoint, track_conversion);
                });
            }
        }

        #[cfg(feature = "minijinja")]
        {
            let view_cfg = cfg;
            app.views().minijinja(move |environment| {
                crate::views::register_minijinja_helpers(environment, view_cfg.clone());
            });
        }

        app.migrations()
            .add(laravel::db::migrations!("database/migrations"));

        app.discover(env!("CARGO_CRATE_NAME"));
    }
}
