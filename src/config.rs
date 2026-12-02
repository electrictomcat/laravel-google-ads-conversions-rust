use std::collections::HashMap;
use std::str::FromStr;

use laravel::config::Env;
use laravel::cookie::SameSite;
use serde::{Deserialize, Serialize};

/// Which Google endpoint receives uploaded offline conversions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UploadApi {
    /// Google Data Manager API (`https://datamanager.googleapis.com/v1/events:ingest`).
    #[default]
    DataManager,
    /// Legacy Google Ads API (`ConversionUploadService.UploadClickConversions`).
    GoogleAds,
}

impl UploadApi {
    /// Returns the string key matching the PHP configuration (`"data_manager"` or `"google_ads"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DataManager => "data_manager",
            Self::GoogleAds => "google_ads",
        }
    }
}

impl FromStr for UploadApi {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "google_ads" => Ok(Self::GoogleAds),
            _ => Ok(Self::DataManager),
        }
    }
}

/// Strategy controlling when persistent tracking cookies are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CookieConsentStrategy {
    /// Always set tracking cookies without waiting for a CMP signal.
    #[default]
    Always,
    /// Never set persistent tracking cookies (rely on ephemeral session / request data only).
    Never,
    /// Inspect configured consent cookies/session keys or a custom resolver.
    Auto,
}

impl CookieConsentStrategy {
    /// Returns the lowercase strategy name (`"always"`, `"never"`, or `"auto"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Never => "never",
            Self::Auto => "auto",
        }
    }
}

impl FromStr for CookieConsentStrategy {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "never" | "disabled" => Ok(Self::Never),
            "auto" => Ok(Self::Auto),
            _ => Ok(Self::Always),
        }
    }
}

/// Fallback when a Consent Mode value cannot be mapped to GRANTED or DENIED.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownConsentFallback {
    /// Fail closed to `DENIED`.
    #[default]
    Denied,
    /// Map unrecognized values to `UNSPECIFIED`.
    Unspecified,
}

/// Configuration for a mapped conversion event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EventConfig {
    /// Simple mapping: internal event name -> Google Ads action name or resource path.
    Action(String),
    /// Detailed mapping with optional default value and currency.
    Detailed {
        action: String,
        #[serde(default)]
        value: Option<f64>,
        #[serde(default)]
        currency: Option<String>,
    },
}

impl EventConfig {
    /// Returns the configured Google Ads conversion action string.
    #[must_use]
    pub fn action(&self) -> &str {
        match self {
            Self::Action(action) => action,
            Self::Detailed { action, .. } => action,
        }
    }

    /// Returns the per-event default value, if configured.
    #[must_use]
    pub fn value(&self) -> Option<f64> {
        match self {
            Self::Action(_) => None,
            Self::Detailed { value, .. } => *value,
        }
    }

    /// Returns the per-event default currency, if configured.
    #[must_use]
    pub fn currency(&self) -> Option<&str> {
        match self {
            Self::Action(_) => None,
            Self::Detailed { currency, .. } => currency.as_deref(),
        }
    }
}

/// Session key names used to retain captured click identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKeysConfig {
    pub gclid: String,
    pub gbraid: String,
    pub wbraid: String,
}

impl Default for SessionKeysConfig {
    fn default() -> Self {
        Self {
            gclid: "google_ads_gclid".to_owned(),
            gbraid: "google_ads_gbraid".to_owned(),
            wbraid: "google_ads_wbraid".to_owned(),
        }
    }
}

/// Cookie names and attributes for click attribution and visitor tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieConfig {
    pub gclid: String,
    pub gbraid: String,
    pub wbraid: String,
    pub visitor_id: String,
    pub lifetime_minutes: u64,
    pub domain: Option<String>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: CookieSameSite,
}

/// SameSite policy wrapper that implements `Serialize`/`Deserialize` cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CookieSameSite {
    #[default]
    Lax,
    Strict,
    None,
}

impl From<CookieSameSite> for SameSite {
    fn from(value: CookieSameSite) -> Self {
        match value {
            CookieSameSite::Lax => Self::Lax,
            CookieSameSite::Strict => Self::Strict,
            CookieSameSite::None => Self::None,
        }
    }
}

impl Default for CookieConfig {
    fn default() -> Self {
        Self {
            gclid: "google_ads_gclid".to_owned(),
            gbraid: "google_ads_gbraid".to_owned(),
            wbraid: "google_ads_wbraid".to_owned(),
            visitor_id: "google_ads_visitor_id".to_owned(),
            lifetime_minutes: 60 * 24 * 90,
            domain: None,
            secure: false,
            http_only: false,
            same_site: CookieSameSite::Lax,
        }
    }
}

/// Enhanced Conversions for Leads settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnhancedConversionsConfig {
    pub enabled: bool,
    pub default_country_calling_code: Option<String>,
}

/// GDPR / ePrivacy cookie consent and retention settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyConfig {
    pub cookie_consent: CookieConsentStrategy,
    pub consent_cookie_names: Vec<String>,
    pub retention_days: u64,
    pub prune_pending: bool,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            cookie_consent: CookieConsentStrategy::Always,
            consent_cookie_names: vec![
                "cookie_consent".to_owned(),
                "cookie_consent_marketing".to_owned(),
                "euconsent-v2".to_owned(),
            ],
            retention_days: 90,
            prune_pending: false,
        }
    }
}

/// Google Consent Mode v2 settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentConfig {
    pub cookie_name: String,
    pub ad_user_data: Option<String>,
    pub ad_personalization: Option<String>,
    pub unknown_maps_to: UnknownConsentFallback,
}

impl Default for ConsentConfig {
    fn default() -> Self {
        Self {
            cookie_name: "cookie_consent".to_owned(),
            ad_user_data: Some("GRANTED".to_owned()),
            ad_personalization: Some("GRANTED".to_owned()),
            unknown_maps_to: UnknownConsentFallback::Denied,
        }
    }
}

/// Click identifier handling options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClickIdentifiersConfig {
    /// Automatically move `0AAAAA*` braid-shaped values supplied as `gclid` into `gbraid`.
    pub autocorrect: bool,
}

impl Default for ClickIdentifiersConfig {
    fn default() -> Self {
        Self { autocorrect: true }
    }
}

/// Alert webhook and email settings for failed / rejected uploads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertConfig {
    pub webhook_url: Option<String>,
    pub mail_to: Option<String>,
    pub alert_on_failure: bool,
    pub alert_on_rejected: bool,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            webhook_url: None,
            mail_to: None,
            alert_on_failure: false,
            alert_on_rejected: true,
        }
    }
}

/// Route configuration for client-side conversion tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteConfig {
    pub enabled: bool,
    pub prefix: String,
    pub track_conversion_path: String,
}

impl Default for RouteConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prefix: "api/google-ads".to_owned(),
            track_conversion_path: "track-conversion".to_owned(),
        }
    }
}

impl RouteConfig {
    /// Returns the full route path (e.g. `"/api/google-ads/track-conversion"`).
    #[must_use]
    pub fn track_endpoint_path(&self) -> String {
        let prefix = self.prefix.trim_matches('/');
        let path = self.track_conversion_path.trim_start_matches('/');
        if prefix.is_empty() {
            format!("/{path}")
        } else if path.is_empty() {
            format!("/{prefix}")
        } else {
            format!("/{prefix}/{path}")
        }
    }
}

/// Full configuration section for `laravel-google-ads-conversions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoogleAdsConversionsConfig {
    pub developer_token: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub refresh_token: Option<String>,
    pub customer_id: String,
    pub login_customer_id: Option<String>,

    pub table: String,

    pub upload_api: UploadApi,
    pub event_source: String,
    pub buffer_ttl_days: u64,
    pub upload_delay_hours: u64,
    pub batch_size: usize,
    pub retention_days: u64,
    pub max_retries: u32,
    pub retry_delay_hours: u64,
    pub validate_only: bool,

    pub session_keys: SessionKeysConfig,
    pub cookies: CookieConfig,
    pub tracked_query_parameters: Vec<String>,
    pub enhanced_conversions: EnhancedConversionsConfig,
    pub privacy: PrivacyConfig,
    pub consent: ConsentConfig,
    pub click_identifiers: ClickIdentifiersConfig,

    pub events: HashMap<String, EventConfig>,
    pub default_value: f64,
    pub default_currency: String,
    pub allow_unmapped_events: bool,

    pub alerts: AlertConfig,
    pub routes: RouteConfig,
}

impl Default for GoogleAdsConversionsConfig {
    fn default() -> Self {
        Self {
            developer_token: None,
            client_id: None,
            client_secret: None,
            refresh_token: None,
            customer_id: String::new(),
            login_customer_id: None,
            table: "leads".to_owned(),
            upload_api: UploadApi::DataManager,
            event_source: "WEB".to_owned(),
            buffer_ttl_days: 2,
            upload_delay_hours: 6,
            batch_size: 2000,
            retention_days: 90,
            max_retries: 5,
            retry_delay_hours: 1,
            validate_only: false,
            session_keys: SessionKeysConfig::default(),
            cookies: CookieConfig::default(),
            tracked_query_parameters: vec![
                "utm_source".to_owned(),
                "utm_medium".to_owned(),
                "utm_campaign".to_owned(),
                "utm_term".to_owned(),
                "utm_content".to_owned(),
                "gad_source".to_owned(),
                "gad_campaignid".to_owned(),
            ],
            enhanced_conversions: EnhancedConversionsConfig::default(),
            privacy: PrivacyConfig::default(),
            consent: ConsentConfig::default(),
            click_identifiers: ClickIdentifiersConfig::default(),
            events: HashMap::new(),
            default_value: 0.0,
            default_currency: "USD".to_owned(),
            allow_unmapped_events: true,
            alerts: AlertConfig::default(),
            routes: RouteConfig::default(),
        }
    }
}

impl GoogleAdsConversionsConfig {
    /// Populate configuration from the application's environment.
    #[must_use]
    pub fn from_env(env: &Env) -> Self {
        let mut cfg = Self {
            developer_token: non_empty_env(env, "GOOGLE_ADS_DEVELOPER_TOKEN"),
            client_id: non_empty_env(env, "GOOGLE_ADS_CLIENT_ID"),
            client_secret: non_empty_env(env, "GOOGLE_ADS_CLIENT_SECRET"),
            refresh_token: non_empty_env(env, "GOOGLE_ADS_REFRESH_TOKEN"),
            customer_id: env
                .get::<String>("GOOGLE_ADS_CUSTOMER_ID")
                .unwrap_or_default()
                .replace('-', ""),
            login_customer_id: non_empty_env(env, "GOOGLE_ADS_LOGIN_CUSTOMER_ID")
                .map(|id| id.replace('-', ""))
                .filter(|id| !id.is_empty()),
            ..Self::default()
        };

        if let Some(table) = non_empty_env(env, "GOOGLE_ADS_TABLE") {
            cfg.table = table;
        }

        if let Some(api) = non_empty_env(env, "GOOGLE_ADS_UPLOAD_API") {
            cfg.upload_api = api.parse().unwrap_or_default();
        }
        if let Some(source) = non_empty_env(env, "GOOGLE_ADS_EVENT_SOURCE") {
            cfg.event_source = source;
        }
        if let Some(max_retries) = env.get::<u32>("GOOGLE_ADS_MAX_RETRIES") {
            cfg.max_retries = max_retries;
        }
        if let Some(retry_delay) = env.get::<u64>("GOOGLE_ADS_RETRY_DELAY_HOURS") {
            cfg.retry_delay_hours = retry_delay;
        }

        cfg.cookies.domain = non_empty_env(env, "SESSION_DOMAIN");
        if let Some(secure) = env.get::<bool>("SESSION_SECURE_COOKIE") {
            cfg.cookies.secure = secure;
        }

        if let Some(enabled) = env.get::<bool>("GOOGLE_ADS_ENHANCED_CONVERSIONS_ENABLED") {
            cfg.enhanced_conversions.enabled = enabled;
        }
        cfg.enhanced_conversions.default_country_calling_code =
            non_empty_env(env, "GOOGLE_ADS_DEFAULT_COUNTRY_CALLING_CODE")
                .or_else(|| non_empty_env(env, "GOOGLE_ADS_DEFAULT_CALLING_CODE"));

        if let Some(strategy) = non_empty_env(env, "GOOGLE_ADS_COOKIE_CONSENT") {
            cfg.privacy.cookie_consent = strategy.parse().unwrap_or_default();
        }
        if let Some(retention) = env.get::<u64>("GOOGLE_ADS_RETENTION_DAYS") {
            cfg.retention_days = retention;
            cfg.privacy.retention_days = retention;
        }

        cfg.alerts.webhook_url = non_empty_env(env, "GOOGLE_ADS_ALERT_WEBHOOK");
        cfg.alerts.mail_to = non_empty_env(env, "GOOGLE_ADS_ALERT_EMAIL");
        if let Some(alert_fail) = env.get::<bool>("GOOGLE_ADS_ALERT_ON_FAILURE") {
            cfg.alerts.alert_on_failure = alert_fail;
        }
        if let Some(alert_rej) = env.get::<bool>("GOOGLE_ADS_ALERT_ON_REJECTED") {
            cfg.alerts.alert_on_rejected = alert_rej;
        }

        cfg
    }

    /// All non-empty cookie names used by the package (for `EncryptCookies::except(...)`).
    #[must_use]
    pub fn cookie_names(&self) -> Vec<String> {
        [
            &self.cookies.gclid,
            &self.cookies.gbraid,
            &self.cookies.wbraid,
            &self.cookies.visitor_id,
        ]
        .into_iter()
        .filter(|name| !name.is_empty())
        .cloned()
        .collect()
    }

    /// Default cookie names used by the package when config is not yet loaded.
    #[must_use]
    pub fn default_cookie_names() -> Vec<String> {
        Self::default().cookie_names()
    }
}

fn non_empty_env(env: &Env, key: &str) -> Option<String> {
    env.get::<String>(key)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
