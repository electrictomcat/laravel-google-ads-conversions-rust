use std::collections::HashMap;

use crate::config::{EventConfig, GoogleAdsConversionsConfig};

/// Resolves an internal event name into its configured Google Ads conversion action,
/// monetary value, and ISO 4217 currency code.
///
/// Supports both exact keys and prefix matching (`"Page Navigation: /pricing"` matches
/// a config entry `"Page Navigation"`).
#[derive(Debug, Clone)]
pub struct EventResolver {
    events: HashMap<String, EventConfig>,
    default_currency: String,
    allow_unmapped_events: bool,
}

impl Default for EventResolver {
    fn default() -> Self {
        let cfg = GoogleAdsConversionsConfig::default();
        Self::from_config(&cfg)
    }
}

impl EventResolver {
    /// Build an `EventResolver` from package configuration.
    #[must_use]
    pub fn from_config(config: &GoogleAdsConversionsConfig) -> Self {
        Self {
            events: config.events.clone(),
            default_currency: config.default_currency.clone(),
            allow_unmapped_events: config.allow_unmapped_events,
        }
    }

    /// Find the Google Ads conversion action string (name, numeric ID, or full resource path).
    #[must_use]
    pub fn action(&self, event: &str) -> Option<String> {
        if let Some(entry) = self.find_entry(event) {
            return Some(entry.action().to_owned());
        }

        if self.allow_unmapped_events {
            Some(event.to_owned())
        } else {
            None
        }
    }

    /// Resolve the conversion value. Call-site value wins, then per-event config, else `None`.
    #[must_use]
    pub fn value(&self, event: &str, call_site_value: Option<f64>) -> Option<f64> {
        if call_site_value.is_some() {
            return call_site_value;
        }

        self.find_entry(event).and_then(EventConfig::value)
    }

    /// Resolve the uppercase ISO 4217 currency code.
    #[must_use]
    pub fn currency(&self, event: &str, call_site_currency: Option<&str>) -> String {
        if let Some(cur) = call_site_currency {
            return cur.trim().to_ascii_uppercase();
        }

        if let Some(cur) = self.find_entry(event).and_then(EventConfig::currency) {
            return cur.trim().to_ascii_uppercase();
        }

        self.default_currency.trim().to_ascii_uppercase()
    }

    fn find_entry(&self, event: &str) -> Option<&EventConfig> {
        if let Some(entry) = self.events.get(event) {
            return Some(entry);
        }

        // Prefix match for events shaped like "Prefix: anything".
        for (key, value) in &self.events {
            if event
                .strip_prefix(key.as_str())
                .is_some_and(|rest| rest.starts_with(": "))
            {
                return Some(value);
            }
        }

        None
    }
}
