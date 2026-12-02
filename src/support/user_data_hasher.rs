use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::GoogleAdsConversionsConfig;

const DOT_INSENSITIVE_DOMAINS: [&str; 2] = ["gmail.com", "googlemail.com"];

static E164_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\+[1-9]\d{6,14}$").expect("valid E.164 regex"));

static EMAIL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]+$").expect("valid email regex"));

/// First-party user identifiers accepted by Enhanced Conversions for Leads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDataInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_number: Option<String>,
}

impl UserDataInput {
    /// Returns the phone number from `phone` or `phone_number`.
    #[must_use]
    pub fn phone_value(&self) -> Option<&str> {
        self.phone
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.phone_number.as_deref().filter(|s| !s.is_empty()))
    }
}

/// SHA-256 hashed user identifier ready for Google Ads / Data Manager upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HashedUserIdentifier {
    HashedEmail(String),
    HashedPhoneNumber(String),
}

/// Normalizes and SHA-256 hashes first-party identifiers for Enhanced Conversions.
#[derive(Debug, Clone, Default)]
pub struct UserDataHasher {
    default_calling_code: Option<String>,
}

impl UserDataHasher {
    /// Create a hasher with an optional default country calling code (e.g. `"1"`, `"44"`).
    #[must_use]
    pub fn new(default_calling_code: Option<String>) -> Self {
        Self {
            default_calling_code,
        }
    }

    /// Create a hasher from package configuration.
    #[must_use]
    pub fn from_config(config: &GoogleAdsConversionsConfig) -> Self {
        Self {
            default_calling_code: config
                .enhanced_conversions
                .default_country_calling_code
                .clone(),
        }
    }

    /// Normalize and hash `email` and `phone` / `phone_number` into Google user identifiers.
    #[must_use]
    pub fn hash_user_identifiers(&self, user_data: &UserDataInput) -> Vec<HashedUserIdentifier> {
        let mut identifiers = Vec::new();

        if let Some(email) = user_data.email.as_deref().filter(|s| !s.is_empty())
            && let Some(hashed) = self.hash_email(email)
        {
            identifiers.push(HashedUserIdentifier::HashedEmail(hashed));
        }

        if let Some(phone) = user_data.phone_value()
            && let Some(hashed) = self.hash_phone(phone)
        {
            identifiers.push(HashedUserIdentifier::HashedPhoneNumber(hashed));
        }

        identifiers
    }

    /// Normalize and SHA-256 hash an email address.
    #[must_use]
    pub fn hash_email(&self, email: &str) -> Option<String> {
        let normalized = self.normalize_email(email)?;
        Some(sha256_hex(&normalized))
    }

    /// Apply ad-platform email normalization: trim, lowercase, strip Gmail dots and `+tag`.
    #[must_use]
    pub fn normalize_email(&self, email: &str) -> Option<String> {
        let normalized = email.trim().to_ascii_lowercase();

        if !EMAIL_RE.is_match(&normalized) {
            return None;
        }

        let (local, domain) = normalized.split_once('@')?;

        let canonical_local = if DOT_INSENSITIVE_DOMAINS.contains(&domain) {
            let before_plus = local.split('+').next().unwrap_or("");
            let stripped = before_plus.replace('.', "");
            if stripped.is_empty() {
                return None;
            }
            stripped
        } else {
            local.to_owned()
        };

        Some(format!("{canonical_local}@{domain}"))
    }

    /// Normalize and SHA-256 hash a phone number to E.164.
    ///
    /// Returns `None` rather than guessing when the number cannot be resolved to E.164.
    #[must_use]
    pub fn hash_phone(&self, phone: &str) -> Option<String> {
        let normalized = self.normalize_phone(phone)?;
        Some(sha256_hex(&normalized))
    }

    /// Reduce a phone number to E.164, or `None` if that isn't possible.
    #[must_use]
    pub fn normalize_phone(&self, phone: &str) -> Option<String> {
        let trimmed = phone.trim();
        let had_plus = trimmed.starts_with('+');

        let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return None;
        }

        if had_plus {
            return valid_e164(&format!("+{digits}"));
        }

        let calling_code = self
            .default_calling_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let Some(calling_code) = calling_code else {
            tracing::warn!(
                "[GoogleAdsConversions] Dropped a phone number with no country code. Set \
                 GOOGLE_ADS_DEFAULT_COUNTRY_CALLING_CODE (e.g. 1 for the US, 44 for the UK) or store numbers in E.164."
            );
            return None;
        };

        let calling_code = calling_code.trim_start_matches('+');

        // A number already carrying the country code should not gain a second.
        if digits.starts_with(calling_code) && digits.len() > calling_code.len() + 6 {
            return valid_e164(&format!("+{digits}"));
        }

        // Strip a national trunk prefix ("0") before prepending the code.
        let national = digits.trim_start_matches('0');
        if national.is_empty() {
            return None;
        }

        valid_e164(&format!("+{calling_code}{national}"))
    }
}

fn valid_e164(candidate: &str) -> Option<String> {
    E164_RE.is_match(candidate).then(|| candidate.to_owned())
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}
