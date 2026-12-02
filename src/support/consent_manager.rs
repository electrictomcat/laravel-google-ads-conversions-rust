use std::fmt;
use std::sync::{Arc, RwLock};

use laravel::http::Request;
use serde::{Deserialize, Serialize};

use crate::config::{CookieConsentStrategy, GoogleAdsConversionsConfig, UnknownConsentFallback};

/// Google Consent Mode v2 signal status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConsentStatus {
    Unspecified,
    Granted,
    Denied,
}

impl ConsentStatus {
    /// Returns the Google Data Manager API consent enum value (`CONSENT_GRANTED` / `CONSENT_DENIED`).
    #[must_use]
    pub const fn to_data_manager_str(self) -> Option<&'static str> {
        match self {
            Self::Granted => Some("CONSENT_GRANTED"),
            Self::Denied => Some("CONSENT_DENIED"),
            Self::Unspecified => None,
        }
    }

    /// Returns the Google Ads REST API enum string (`"GRANTED"`, `"DENIED"`, or `"UNSPECIFIED"`).
    #[must_use]
    pub const fn to_google_ads_str(self) -> &'static str {
        match self {
            Self::Granted => "GRANTED",
            Self::Denied => "DENIED",
            Self::Unspecified => "UNSPECIFIED",
        }
    }
}

/// Resolved Google Consent Mode v2 signals attached to an uploaded conversion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentSignal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ad_user_data: Option<ConsentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ad_personalization: Option<ConsentStatus>,
}

/// Consent value supplied at conversion recording time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConsentValue {
    Bool(bool),
    String(String),
}

impl From<bool> for ConsentValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<&str> for ConsentValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for ConsentValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

/// Consent input accepted by `GoogleAdsConversions::record` and `ConversionPayload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConsentInput {
    /// Apply a boolean consent flag to both `ad_user_data` and `ad_personalization`.
    Both(bool),
    /// Specify individual `ad_user_data` and `ad_personalization` values.
    Detailed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ad_user_data: Option<ConsentValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ad_personalization: Option<ConsentValue>,
    },
}

impl ConsentInput {
    /// Convenience constructor setting both consent signals to a string or boolean value.
    #[must_use]
    pub fn detailed(
        ad_user_data: Option<impl Into<ConsentValue>>,
        ad_personalization: Option<impl Into<ConsentValue>>,
    ) -> Self {
        Self::Detailed {
            ad_user_data: ad_user_data.map(Into::into),
            ad_personalization: ad_personalization.map(Into::into),
        }
    }
}

impl From<bool> for ConsentInput {
    fn from(value: bool) -> Self {
        Self::Both(value)
    }
}

type CookieConsentResolver = Arc<dyn Fn(&Request) -> bool + Send + Sync>;

/// Evaluates GDPR/ePrivacy cookie consent gates and resolves Google Consent Mode v2 signals.
#[derive(Clone)]
pub struct ConsentManager {
    cookie_consent: CookieConsentStrategy,
    consent_cookie_names: Vec<String>,
    default_ad_user_data: Option<String>,
    default_ad_personalization: Option<String>,
    unknown_maps_to: UnknownConsentFallback,
    custom_resolver: Arc<RwLock<Option<CookieConsentResolver>>>,
}

impl fmt::Debug for ConsentManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsentManager")
            .field("cookie_consent", &self.cookie_consent)
            .field("consent_cookie_names", &self.consent_cookie_names)
            .field("default_ad_user_data", &self.default_ad_user_data)
            .field(
                "default_ad_personalization",
                &self.default_ad_personalization,
            )
            .field("unknown_maps_to", &self.unknown_maps_to)
            .field(
                "has_custom_resolver",
                &self.custom_resolver.read().is_ok_and(|g| g.is_some()),
            )
            .finish()
    }
}

impl Default for ConsentManager {
    fn default() -> Self {
        Self::from_config(&GoogleAdsConversionsConfig::default())
    }
}

impl ConsentManager {
    /// Build a `ConsentManager` from package configuration.
    #[must_use]
    pub fn from_config(config: &GoogleAdsConversionsConfig) -> Self {
        Self {
            cookie_consent: config.privacy.cookie_consent,
            consent_cookie_names: config.privacy.consent_cookie_names.clone(),
            default_ad_user_data: config.consent.ad_user_data.clone(),
            default_ad_personalization: config.consent.ad_personalization.clone(),
            unknown_maps_to: config.consent.unknown_maps_to,
            custom_resolver: Arc::new(RwLock::new(None)),
        }
    }

    /// Install a custom cookie-consent resolver on this manager instance.
    pub fn determine_cookie_consent_using<F>(&self, resolver: F)
    where
        F: Fn(&Request) -> bool + Send + Sync + 'static,
    {
        if let Ok(mut guard) = self.custom_resolver.write() {
            *guard = Some(Arc::new(resolver));
        }
    }

    /// Remove any custom cookie-consent resolver.
    pub fn reset_resolvers(&self) {
        if let Ok(mut guard) = self.custom_resolver.write() {
            *guard = None;
        }
    }

    /// Check whether persistent marketing cookies may be queued on the given request.
    #[must_use]
    pub fn has_cookie_consent(&self, request: &Request) -> bool {
        if let Ok(guard) = self.custom_resolver.read()
            && let Some(resolver) = guard.as_ref()
        {
            return resolver(request);
        }

        match self.cookie_consent {
            CookieConsentStrategy::Always => true,
            CookieConsentStrategy::Never => false,
            CookieConsentStrategy::Auto => {
                for name in &self.consent_cookie_names {
                    if let Some(cookie_val) = request.cookie(name)
                        && is_consent_str_truthy(&cookie_val)
                    {
                        return true;
                    }

                    if let Ok(session) = request.session()
                        && let Some(session_val) = session.get::<serde_json::Value>(name)
                        && is_consent_json_truthy(&session_val)
                    {
                        return true;
                    }
                }

                false
            }
        }
    }

    /// Resolve a [`ConsentSignal`] from per-conversion override or package defaults.
    #[must_use]
    pub fn resolve_consent(&self, consent_data: Option<&ConsentInput>) -> Option<ConsentSignal> {
        let (override_user_data, override_personalization) = match consent_data {
            Some(ConsentInput::Both(flag)) => (
                Some(ConsentValue::Bool(*flag)),
                Some(ConsentValue::Bool(*flag)),
            ),
            Some(ConsentInput::Detailed {
                ad_user_data,
                ad_personalization,
            }) => (ad_user_data.clone(), ad_personalization.clone()),
            None => (None, None),
        };

        let user_data = override_user_data
            .or_else(|| self.default_ad_user_data.clone().map(ConsentValue::String));
        let personalization = override_personalization.or_else(|| {
            self.default_ad_personalization
                .clone()
                .map(ConsentValue::String)
        });

        if user_data.is_none() && personalization.is_none() {
            return None;
        }

        Some(ConsentSignal {
            ad_user_data: user_data.map(|v| self.map_value_to_status(&v)),
            ad_personalization: personalization.map(|v| self.map_value_to_status(&v)),
        })
    }

    /// Map a boolean or string value into [`ConsentStatus`].
    ///
    /// Unrecognized strings fail closed to [`ConsentStatus::Denied`] unless
    /// `consent.unknown_maps_to` is configured as `UnknownConsentFallback::Unspecified`.
    #[must_use]
    pub fn map_value_to_status(&self, value: &ConsentValue) -> ConsentStatus {
        match value {
            ConsentValue::Bool(true) => ConsentStatus::Granted,
            ConsentValue::Bool(false) => ConsentStatus::Denied,
            ConsentValue::String(s) => self.map_str_to_status(s),
        }
    }

    /// Map a string consent value into [`ConsentStatus`].
    #[must_use]
    pub fn map_str_to_status(&self, status: &str) -> ConsentStatus {
        let normalized = status.trim().to_ascii_uppercase();
        match normalized.as_str() {
            "GRANTED" | "TRUE" | "1" | "ALLOW" | "ACCEPTED" => ConsentStatus::Granted,
            "DENIED" | "FALSE" | "0" | "REJECT" | "DISALLOW" => ConsentStatus::Denied,
            _ => {
                tracing::warn!(
                    "[GoogleAdsConversions] Unrecognised consent value '{normalized}'; treating it as configured fallback."
                );
                match self.unknown_maps_to {
                    UnknownConsentFallback::Unspecified => ConsentStatus::Unspecified,
                    UnknownConsentFallback::Denied => ConsentStatus::Denied,
                }
            }
        }
    }
}

fn is_consent_json_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_i64() == Some(1) || n.as_u64() == Some(1),
        serde_json::Value::String(s) => is_consent_str_truthy(s),
        serde_json::Value::Object(map) => {
            json_field_truthy(map.get("marketing"))
                || json_field_truthy(map.get("ad_storage"))
                || json_field_truthy(map.get("analytics"))
                || json_field_truthy(map.get("all"))
        }
        _ => false,
    }
}

fn json_field_truthy(val: Option<&serde_json::Value>) -> bool {
    match val {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(serde_json::Value::String(s)) => !s.is_empty() && s != "0" && s != "false",
        Some(serde_json::Value::Array(a)) => !a.is_empty(),
        Some(serde_json::Value::Object(o)) => !o.is_empty(),
        _ => false,
    }
}

fn is_consent_str_truthy(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "true" | "1" | "yes" | "granted" | "accepted" | "all"
    ) {
        return true;
    }

    if normalized.starts_with('{')
        && normalized.ends_with('}')
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(&normalized)
    {
        return json_field_truthy(map.get("marketing"))
            || json_field_truthy(map.get("ad_storage"))
            || json_field_truthy(map.get("analytics"))
            || json_field_truthy(map.get("all"));
    }

    false
}
