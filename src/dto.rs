use std::collections::HashMap;

use laravel::http::Request;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::support::{ConsentInput, UserDataInput};

/// Status lifecycle for a stored offline conversion entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionStatus {
    #[default]
    Pending,
    Uploaded,
    Failed,
    Rejected,
}

/// A conversion record buffered in cache and persisted inside a lead's JSON `conversions` column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversionRecord {
    pub event: String,
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    pub currency: String,
    pub status: ConversionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gclid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gbraid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wbraid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub identifier_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent: Option<ConsentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_identifiers: Option<UserDataInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_at: Option<i64>,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Visitor tracking data captured by [`crate::CaptureGclid`] and buffered in cache.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackingData {
    pub visitor_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing_page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gclid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gbraid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wbraid: Option<String>,
    #[serde(flatten)]
    pub tracked_parameters: HashMap<String, Option<String>>,
}

/// Standalone conversion payload used by `ConversionUploader::upload_payloads`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversionPayload {
    #[serde(alias = "event")]
    pub event_name: String,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default, alias = "orderId")]
    pub order_id: Option<String>,
    #[serde(default)]
    pub timestamp: i64,
    #[serde(default)]
    pub gclid: Option<String>,
    #[serde(default)]
    pub gbraid: Option<String>,
    #[serde(default)]
    pub wbraid: Option<String>,
    #[serde(default)]
    pub fbclid: Option<String>,
    #[serde(default)]
    pub fbc: Option<String>,
    #[serde(default)]
    pub fbp: Option<String>,
    #[serde(default)]
    pub msclkid: Option<String>,
    #[serde(default)]
    pub ttclid: Option<String>,
    #[serde(default, alias = "liFatId")]
    pub li_fat_id: Option<String>,
    #[serde(default, alias = "user", alias = "user_identifiers")]
    pub user_data: UserDataPayload,
    #[serde(default)]
    pub consent: Option<ConsentInput>,
    #[serde(default)]
    pub custom_data: HashMap<String, Value>,
    #[serde(default = "default_action_source")]
    pub action_source: String,
    #[serde(default, alias = "landing_page")]
    pub event_source_url: Option<String>,
}

fn default_action_source() -> String {
    "website".to_owned()
}

/// First-party user data carried inside [`ConversionPayload`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserDataPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_user_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fbc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fbp: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

impl From<&UserDataPayload> for UserDataInput {
    fn from(value: &UserDataPayload) -> Self {
        Self {
            email: value.email.clone(),
            phone: value.phone.clone(),
            phone_number: value.phone_number.clone(),
        }
    }
}

impl ConversionPayload {
    /// Construct a new payload with sensible defaults (`timestamp = now`, `currency = "USD"`).
    #[must_use]
    pub fn new(event_name: impl Into<String>) -> Self {
        Self {
            event_name: event_name.into(),
            value: None,
            currency: Some("USD".to_owned()),
            order_id: None,
            timestamp: laravel::time::Timestamp::now().as_second(),
            gclid: None,
            gbraid: None,
            wbraid: None,
            fbclid: None,
            fbc: None,
            fbp: None,
            msclkid: None,
            ttclid: None,
            li_fat_id: None,
            user_data: UserDataPayload::default(),
            consent: None,
            custom_data: HashMap::new(),
            action_source: default_action_source(),
            event_source_url: None,
        }
    }

    /// Populate missing `client_ip`, `client_user_agent`, and `event_source_url` from a request.
    #[must_use]
    pub fn with_request(mut self, request: &Request) -> Self {
        if self.user_data.client_ip.as_deref().unwrap_or("").is_empty() {
            self.user_data.client_ip = Some(request.ip().to_string());
        }

        if self
            .user_data
            .client_user_agent
            .as_deref()
            .unwrap_or("")
            .is_empty()
        {
            self.user_data.client_user_agent = request.header("user-agent").map(str::to_owned);
        }

        if self.event_source_url.as_deref().unwrap_or("").is_empty() {
            self.event_source_url = Some(request.full_url());
        }

        self
    }

    /// Return any active click identifier across supported ad platforms.
    #[must_use]
    pub fn primary_click_id(&self) -> Option<&str> {
        self.gclid
            .as_deref()
            .or(self.gbraid.as_deref())
            .or(self.wbraid.as_deref())
            .or(self.fbclid.as_deref())
            .or(self.msclkid.as_deref())
            .or(self.ttclid.as_deref())
            .or(self.li_fat_id.as_deref())
    }
}
