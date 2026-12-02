use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, RwLock};

use laravel::cache;
use laravel::http::client::{self, Response};
use laravel::mail;
use laravel::time::{Dates, Timestamp, ToSpan};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::{GoogleAdsConversionsConfig, UploadApi};
use crate::contracts::{HasConversions, LeadStore};
use crate::dto::{ConversionPayload, ConversionRecord, ConversionStatus};
use crate::error::{GoogleAdsError, Result};
use crate::events::{ConversionRejected, ConversionUploadFailed, ConversionsUploaded};
use crate::mail::ConversionAlertMail;
use crate::models::{DatabaseLeadStore, Lead};
use crate::support::{
    ClickIdentifier, ConsentManager, ConsentSignal, EventResolver, GoogleAdsSetup,
    HashedUserIdentifier, UserDataHasher, UserDataInput,
};

static RESOURCE_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^customers/(\d+)/conversionActions/(\d+)$").expect("valid resource name regex")
});
static NUMERIC_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d+$").expect("valid numeric regex"));
static EVENTS_INDEX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bevents\[(\d+)\]").expect("valid events index regex"));

/// Prepared Google click conversion ready for Data Manager or Google Ads REST serialization.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedClickConversion {
    pub conversion_action: String,
    pub conversion_date_time: String,
    pub currency_code: String,
    pub conversion_value: Option<f64>,
    pub order_id: Option<String>,
    pub gclid: Option<String>,
    pub gbraid: Option<String>,
    pub wbraid: Option<String>,
    pub consent: Option<ConsentSignal>,
    pub user_identifiers: Vec<HashedUserIdentifier>,
}

impl PreparedClickConversion {
    /// Whether Google has at least one click identifier or user identifier to match against.
    #[must_use]
    pub fn is_attributable(&self) -> bool {
        self.gclid.as_deref().is_some_and(|s| !s.is_empty())
            || self.gbraid.as_deref().is_some_and(|s| !s.is_empty())
            || self.wbraid.as_deref().is_some_and(|s| !s.is_empty())
            || !self.user_identifiers.is_empty()
    }
}

/// Result of [`ConversionUploader::probe_account`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeAccountResult {
    pub success: bool,
    pub message: String,
    pub descriptive_name: Option<String>,
    pub currency: Option<String>,
    pub time_zone: Option<String>,
}

/// A single diagnostic alert reported by Google Ads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticAlert {
    pub error: String,
    pub rate: f64,
}

/// Summary row returned by [`ConversionUploader::upload_diagnostics`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticRow {
    pub status: String,
    pub successful_count: i64,
    pub failed_count: i64,
    pub last_upload: Option<String>,
    pub alerts: Vec<DiagnosticAlert>,
}

/// Result of [`ConversionUploader::upload_diagnostics`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UploadDiagnosticsResult {
    pub ok: bool,
    pub message: String,
    pub rows: Vec<DiagnosticRow>,
}

/// Result of [`ConversionUploader::upload_payloads`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UploadPayloadsResult {
    pub count: usize,
    pub errors: Vec<String>,
}

/// Optional stub override for testing `ConversionUploader` without network calls.
pub type StubUploaderFn =
    Arc<dyn Fn(&[PreparedClickConversion], bool) -> Result<HashMap<usize, String>> + Send + Sync>;

/// Talks to the Google Data Manager API (or legacy Google Ads API): builds payloads,
/// batches pending conversions across leads, handles retries/rejections, and sends alerts.
#[derive(Clone)]
pub struct ConversionUploader {
    config: GoogleAdsConversionsConfig,
    consent_manager: ConsentManager,
    store: Arc<dyn LeadStore>,
    access_token: Arc<RwLock<Option<String>>>,
    stub_sender: Arc<RwLock<Option<StubUploaderFn>>>,
}

impl std::fmt::Debug for ConversionUploader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConversionUploader")
            .field("customer_id", &self.config.customer_id)
            .field("upload_api", &self.config.upload_api)
            .finish_non_exhaustive()
    }
}

impl ConversionUploader {
    /// Google keeps click data for 90 days; nothing older can be attributed.
    pub const CLICK_RETENTION_DAYS: i64 = 90;
    pub const DATA_MANAGER_INGEST_ENDPOINT: &'static str =
        "https://datamanager.googleapis.com/v1/events:ingest";
    pub const UPLOAD_API_DATA_MANAGER: &'static str = "data_manager";
    pub const UPLOAD_API_GOOGLE_ADS: &'static str = "google_ads";

    /// Construct a new uploader.
    #[must_use]
    pub fn new(
        config: GoogleAdsConversionsConfig,
        consent_manager: ConsentManager,
        store: Arc<dyn LeadStore>,
    ) -> Self {
        Self {
            config,
            consent_manager,
            store,
            access_token: Arc::new(RwLock::new(None)),
            stub_sender: Arc::new(RwLock::new(None)),
        }
    }

    /// Construct an uploader with default `DatabaseLeadStore`.
    #[must_use]
    pub fn from_config(config: GoogleAdsConversionsConfig) -> Self {
        let consent_manager = ConsentManager::from_config(&config);
        let store: Arc<dyn LeadStore> = Arc::new(DatabaseLeadStore::from_config(&config));
        Self::new(config, consent_manager, store)
    }

    /// Drop the memoized OAuth access token.
    pub fn forget_client(&self) {
        if let Ok(mut guard) = self.access_token.write() {
            *guard = None;
        }
    }

    /// Install an in-memory upload handler for unit/integration tests.
    pub fn set_stub_sender(&self, stub: Option<StubUploaderFn>) {
        if let Ok(mut guard) = self.stub_sender.write() {
            *guard = stub;
        }
    }

    /// Sweep every lead with pending or eligible failed conversions and upload in batches.
    pub async fn upload_pending_conversions(
        &self,
        force_delay_hours: Option<u64>,
        validate_only: Option<bool>,
    ) -> laravel::Result<usize> {
        let cfg = self.live_config();
        let events = EventResolver::from_config(&cfg);
        let hasher = UserDataHasher::from_config(&cfg);

        let delay_hours = force_delay_hours.unwrap_or(cfg.upload_delay_hours);
        let now_ts = Timestamp::from(laravel::now());
        let threshold_ts = now_ts.as_second() - i64::try_from(delay_hours).unwrap_or(6) * 3600;

        let retry_delay_hours = if force_delay_hours.is_some() {
            0
        } else {
            cfg.retry_delay_hours
        };
        let retry_threshold_ts =
            now_ts.as_second() - i64::try_from(retry_delay_hours).unwrap_or(1) * 3600;

        let max_retries = cfg.max_retries;
        let batch_size = cfg.batch_size.max(1);
        let is_validate_only = validate_only.unwrap_or(cfg.validate_only);

        let mut leads = self.store.find_with_conversions().await?;
        let mut batch_items: Vec<BatchItem> = Vec::new();
        let mut total_uploaded = 0_usize;

        for lead in &mut leads {
            let conversions = lead.get_conversions().to_vec();
            let lead_id = lead.id;

            for (index, conversion) in conversions.iter().enumerate() {
                if conversion.status != ConversionStatus::Pending
                    && conversion.status != ConversionStatus::Failed
                {
                    continue;
                }

                // If the click is older than 90 days, Google refuses it permanently.
                if conversion.timestamp > 0 {
                    let click_ts = Timestamp::from_second(conversion.timestamp).unwrap_or(now_ts);
                    let age_days = (now_ts.as_second() - click_ts.as_second()).abs() / 86_400;
                    if age_days > Self::CLICK_RETENTION_DAYS {
                        if !is_validate_only {
                            self.mark_conversion_rejected(
                                lead,
                                index,
                                &format!(
                                    "Click is older than {} days and can never be attributed.",
                                    Self::CLICK_RETENTION_DAYS
                                ),
                                &cfg,
                            )
                            .await?;
                        }
                        continue;
                    }
                }

                if conversion.status == ConversionStatus::Pending {
                    if conversion.timestamp > threshold_ts {
                        continue;
                    }
                } else if conversion.status == ConversionStatus::Failed {
                    let retry_count = conversion.retry_count.unwrap_or(0);
                    if retry_count >= max_retries {
                        if !is_validate_only {
                            self.mark_conversion_rejected(
                                lead,
                                index,
                                &format!("Exceeded maximum retries ({max_retries})."),
                                &cfg,
                            )
                            .await?;
                        }
                        continue;
                    }

                    let failed_at = conversion.failed_at.unwrap_or(0);
                    if failed_at > retry_threshold_ts {
                        continue;
                    }
                }

                let Some(action) = events.action(&conversion.event) else {
                    tracing::warn!(
                        "[GoogleAdsConversions] No conversion action mapped for event: {}",
                        conversion.event
                    );
                    continue;
                };

                let Some(resource_name) = self.resolve_action_resource_name(&action).await else {
                    tracing::warn!(
                        "[GoogleAdsConversions] Could not resolve resource name for action: {action}"
                    );
                    continue;
                };

                let click =
                    self.build_click_conversion(lead, conversion, &resource_name, &cfg, &hasher);

                if !click.is_attributable() {
                    tracing::warn!(
                        "[GoogleAdsConversions] Skipping '{}': no click identifier and no user identifiers to attribute it with.",
                        conversion.event
                    );
                    continue;
                }

                batch_items.push(BatchItem {
                    lead_id,
                    lead_snapshot: lead.clone(),
                    index,
                    conversion: conversion.clone(),
                    click,
                });

                if batch_items.len() >= batch_size {
                    let batch = std::mem::take(&mut batch_items);
                    total_uploaded += self.process_batch(batch, Some(is_validate_only)).await?;
                }
            }
        }

        if !batch_items.is_empty() {
            total_uploaded += self
                .process_batch(batch_items, Some(is_validate_only))
                .await?;
        }

        Ok(total_uploaded)
    }

    /// Upload a standalone slice of [`ConversionPayload`]s without touching the database queue.
    pub async fn upload_payloads(
        &self,
        payloads: &[ConversionPayload],
        validate_only: bool,
    ) -> UploadPayloadsResult {
        let cfg = self.live_config();
        let events = EventResolver::from_config(&cfg);
        let hasher = UserDataHasher::from_config(&cfg);

        let mut clicks = Vec::new();
        let mut errors = Vec::new();

        for payload in payloads {
            let Some(action) = events.action(&payload.event_name) else {
                errors.push(format!(
                    "No conversion action mapped for event: {}",
                    payload.event_name
                ));
                continue;
            };

            let Some(resource_name) = self.resolve_action_resource_name(&action).await else {
                errors.push(format!(
                    "Could not resolve resource name for action: {action}"
                ));
                continue;
            };

            let click =
                self.build_click_conversion_from_payload(payload, &resource_name, &cfg, &hasher);

            if !click.is_attributable() {
                errors.push(format!(
                    "Conversion '{}' has no click identifier and no user identifiers.",
                    payload.event_name
                ));
                continue;
            }

            clicks.push(click);
        }

        if clicks.is_empty() {
            return UploadPayloadsResult { count: 0, errors };
        }

        let total = clicks.len();
        match self
            .send_conversions_to_google(&clicks, validate_only, &cfg)
            .await
        {
            Ok(rejected) => {
                let rejected_count = rejected.len();
                for msg in rejected.into_values() {
                    errors.push(msg);
                }
                UploadPayloadsResult {
                    count: total.saturating_sub(rejected_count),
                    errors,
                }
            }
            Err(err) => {
                tracing::error!("[GoogleAdsConversions] Payload upload error: {err}");
                errors.push(err.to_string());
                UploadPayloadsResult { count: 0, errors }
            }
        }
    }

    /// Make one lightweight authenticated Google Ads REST query to verify credentials.
    pub async fn probe_account(&self) -> ProbeAccountResult {
        let cfg = self.live_config();
        let customer_id = cfg.customer_id.replace('-', "");

        let query = "SELECT customer.descriptive_name, customer.currency_code, customer.time_zone FROM customer LIMIT 1";
        let response = match self.google_ads_search(&customer_id, query, &cfg).await {
            Ok(json) => json,
            Err(err) => {
                return ProbeAccountResult {
                    success: false,
                    message: err.to_string(),
                    descriptive_name: None,
                    currency: None,
                    time_zone: None,
                };
            }
        };

        let first = response
            .get("results")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first());

        let Some(row) = first else {
            return ProbeAccountResult {
                success: false,
                message: "Authenticated, but the account returned no rows.".to_owned(),
                descriptive_name: None,
                currency: None,
                time_zone: None,
            };
        };

        let customer = row.get("customer");
        ProbeAccountResult {
            success: true,
            message: "OK".to_owned(),
            descriptive_name: customer
                .and_then(|c| c.get("descriptiveName"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            currency: customer
                .and_then(|c| c.get("currencyCode"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            time_zone: customer
                .and_then(|c| c.get("timeZone"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    }

    /// Fetch Google's account-level offline conversion upload diagnostics.
    pub async fn upload_diagnostics(&self) -> UploadDiagnosticsResult {
        let cfg = self.live_config();
        let customer_id = cfg.customer_id.replace('-', "");

        let query = "SELECT \
            offline_conversion_upload_client_summary.client, \
            offline_conversion_upload_client_summary.status, \
            offline_conversion_upload_client_summary.total_event_count, \
            offline_conversion_upload_client_summary.successful_event_count, \
            offline_conversion_upload_client_summary.pending_event_count, \
            offline_conversion_upload_client_summary.last_upload_date_time, \
            offline_conversion_upload_client_summary.alerts \
            FROM offline_conversion_upload_client_summary";

        let response = match self.google_ads_search(&customer_id, query, &cfg).await {
            Ok(json) => json,
            Err(err) => {
                return UploadDiagnosticsResult {
                    ok: false,
                    message: err.to_string(),
                    rows: Vec::new(),
                };
            }
        };

        let mut rows = Vec::new();
        if let Some(results) = response.get("results").and_then(Value::as_array) {
            for row in results {
                let Some(summary) = row.get("offlineConversionUploadClientSummary") else {
                    continue;
                };

                let total = json_as_i64(summary.get("totalEventCount")).unwrap_or(0);
                let successful = json_as_i64(summary.get("successfulEventCount")).unwrap_or(0);

                let mut alerts = Vec::new();
                if let Some(alert_arr) = summary.get("alerts").and_then(Value::as_array) {
                    for alert in alert_arr {
                        let error_str = describe_upload_error(alert.get("error"));
                        let rate = alert
                            .get("errorPercentage")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0);
                        alerts.push(DiagnosticAlert {
                            error: error_str,
                            rate,
                        });
                    }
                }

                let status = summary
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("UNKNOWN")
                    .to_owned();

                let last_upload = summary
                    .get("lastUploadDateTime")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);

                rows.push(DiagnosticRow {
                    status,
                    successful_count: successful,
                    failed_count: (total - successful).max(0),
                    last_upload,
                    alerts,
                });
            }
        }

        UploadDiagnosticsResult {
            ok: true,
            message: "OK".to_owned(),
            rows,
        }
    }

    /// Translate a conversion action name, numeric ID, or resource name to its full resource name.
    pub async fn resolve_action_resource_name(&self, action: &str) -> Option<String> {
        let trimmed = action.trim();
        if RESOURCE_NAME_RE.is_match(trimmed) {
            return Some(trimmed.to_owned());
        }

        let cfg = self.live_config();
        let customer_id = cfg.customer_id.replace('-', "");

        if !customer_id.is_empty() && NUMERIC_ID_RE.is_match(trimmed) {
            return Some(format!(
                "customers/{customer_id}/conversionActions/{trimmed}"
            ));
        }

        let mut hasher = Sha256::new();
        hasher.update(action.as_bytes());
        let action_hash = hex::encode(hasher.finalize());
        let cache_key = format!("google_ads_conversion_action:{customer_id}:{action_hash}");

        if let Ok(Some(cached)) = cache::get::<String>(&cache_key).await
            && !cached.is_empty()
        {
            return Some(cached);
        }

        // Backslash first, then single quote.
        let escaped_action = action.replace('\\', "\\\\").replace('\'', "\\'");
        let query = format!(
            "SELECT conversion_action.resource_name FROM conversion_action WHERE conversion_action.name = '{escaped_action}'"
        );

        match self.google_ads_search(&customer_id, &query, &cfg).await {
            Ok(json) => {
                let resource_name = json
                    .get("results")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|row| row.get("conversionAction"))
                    .and_then(|ca| ca.get("resourceName"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);

                if let Some(ref name) = resource_name {
                    let _ = cache::put(&cache_key, name, 7.days()).await;
                }
                resource_name
            }
            Err(err) => {
                tracing::error!(
                    "[GoogleAdsConversions] Failed to resolve action '{action}': {err}"
                );
                None
            }
        }
    }

    /// Build a Google Data Manager API `events:ingest` JSON payload from prepared conversions.
    #[must_use]
    pub fn build_data_manager_payload(
        &self,
        clicks: &[PreparedClickConversion],
        validate_only: bool,
    ) -> Value {
        let cfg = self.live_config();
        self.build_data_manager_payload_with_config(clicks, validate_only, &cfg)
    }

    fn build_data_manager_payload_with_config(
        &self,
        clicks: &[PreparedClickConversion],
        validate_only: bool,
        cfg: &GoogleAdsConversionsConfig,
    ) -> Value {
        let operating_account_id = cfg.customer_id.replace('-', "");
        let login_account_id = cfg
            .login_customer_id
            .as_deref()
            .map(|id| id.replace('-', ""))
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| operating_account_id.clone());

        let mut destinations_by_key: BTreeMap<String, Value> = BTreeMap::new();
        let mut destination_order: Vec<String> = Vec::new();
        let mut events: Vec<Value> = Vec::with_capacity(clicks.len());
        let mut has_user_data = false;

        for click in clicks {
            let (action_account_id, action_id) =
                if let Some(caps) = RESOURCE_NAME_RE.captures(&click.conversion_action) {
                    (caps[1].to_owned(), caps[2].to_owned())
                } else {
                    (
                        operating_account_id.clone(),
                        click.conversion_action.clone(),
                    )
                };

            let dest_key = format!("{action_account_id}:{action_id}");
            if !destinations_by_key.contains_key(&dest_key) {
                let reference = format!("dest_{}", destination_order.len() + 1);
                let mut dest = json!({
                    "reference": reference,
                    "operatingAccount": {
                        "accountType": "GOOGLE_ADS",
                        "accountId": action_account_id,
                    },
                    "productDestinationId": action_id,
                });

                if !login_account_id.is_empty() {
                    dest["loginAccount"] = json!({
                        "accountType": "GOOGLE_ADS",
                        "accountId": login_account_id,
                    });
                }

                destinations_by_key.insert(dest_key.clone(), dest);
                destination_order.push(dest_key.clone());
            }

            let dest_reference = destinations_by_key[&dest_key]["reference"]
                .as_str()
                .unwrap_or("dest_1")
                .to_owned();

            let mut event = json!({
                "destinationReferences": [dest_reference],
                "eventTimestamp": format_rfc3339_timestamp(&click.conversion_date_time),
                "eventSource": cfg.event_source,
            });

            let mut ad_identifiers = serde_json::Map::new();
            if let Some(ref gclid) = click.gclid
                && !gclid.is_empty()
            {
                ad_identifiers.insert("gclid".to_owned(), Value::String(gclid.clone()));
            }
            if let Some(ref gbraid) = click.gbraid
                && !gbraid.is_empty()
            {
                ad_identifiers.insert("gbraid".to_owned(), Value::String(gbraid.clone()));
            }
            if let Some(ref wbraid) = click.wbraid
                && !wbraid.is_empty()
            {
                ad_identifiers.insert("wbraid".to_owned(), Value::String(wbraid.clone()));
            }
            if !ad_identifiers.is_empty() {
                event["adIdentifiers"] = Value::Object(ad_identifiers);
            }

            if let Some(val) = click.conversion_value {
                event["conversionValue"] = json!(val);
            }
            if !click.currency_code.is_empty() {
                event["currency"] = Value::String(click.currency_code.clone());
            }
            if let Some(ref order_id) = click.order_id
                && !order_id.is_empty()
            {
                event["transactionId"] = Value::String(order_id.clone());
            }

            if let Some(ref consent) = click.consent {
                let mut consent_obj = serde_json::Map::new();
                if let Some(ad_user_data) =
                    consent.ad_user_data.and_then(|s| s.to_data_manager_str())
                {
                    consent_obj.insert(
                        "adUserData".to_owned(),
                        Value::String(ad_user_data.to_owned()),
                    );
                }
                if let Some(ad_pers) = consent
                    .ad_personalization
                    .and_then(|s| s.to_data_manager_str())
                {
                    consent_obj.insert(
                        "adPersonalization".to_owned(),
                        Value::String(ad_pers.to_owned()),
                    );
                }
                if !consent_obj.is_empty() {
                    event["consent"] = Value::Object(consent_obj);
                }
            }

            if !click.user_identifiers.is_empty() {
                let mut ui_list = Vec::new();
                for ident in &click.user_identifiers {
                    match ident {
                        HashedUserIdentifier::HashedEmail(h) => {
                            ui_list.push(json!({ "emailAddress": h }));
                        }
                        HashedUserIdentifier::HashedPhoneNumber(h) => {
                            ui_list.push(json!({ "phoneNumber": h }));
                        }
                    }
                }
                if !ui_list.is_empty() {
                    event["userData"] = json!({ "userIdentifiers": ui_list });
                    has_user_data = true;
                }
            }

            events.push(event);
        }

        let ordered_destinations: Vec<Value> = destination_order
            .into_iter()
            .filter_map(|k| destinations_by_key.remove(&k))
            .collect();

        let mut payload = json!({
            "destinations": ordered_destinations,
            "events": events,
            "validateOnly": validate_only,
        });

        if has_user_data {
            payload["encoding"] = Value::String("HEX".to_owned());
        }

        payload
    }

    /// Construct a [`PreparedClickConversion`] from a stored [`Lead`] and [`ConversionRecord`].
    #[must_use]
    pub fn build_click_conversion(
        &self,
        lead: &Lead,
        conversion: &ConversionRecord,
        resource_name: &str,
        cfg: &GoogleAdsConversionsConfig,
        hasher: &UserDataHasher,
    ) -> PreparedClickConversion {
        let mut click = PreparedClickConversion {
            conversion_action: resource_name.to_owned(),
            conversion_date_time: format_google_ads_datetime(conversion.timestamp),
            currency_code: if conversion.currency.is_empty() {
                cfg.default_currency.clone()
            } else {
                conversion.currency.clone()
            },
            conversion_value: conversion.value,
            order_id: conversion.order_id.clone().filter(|s| !s.is_empty()),
            gclid: None,
            gbraid: None,
            wbraid: None,
            consent: self
                .consent_manager
                .resolve_consent(conversion.consent.as_ref()),
            user_identifiers: Vec::new(),
        };

        let identifier_type = self.assign_click_identifier(
            &mut click,
            conversion.gclid.as_deref().or(lead.get_gclid()),
            conversion.gbraid.as_deref().or(lead.get_gbraid()),
            conversion.wbraid.as_deref().or(lead.get_wbraid()),
            cfg.click_identifiers.autocorrect,
        );

        if let Some(ref ui) = conversion.user_identifiers {
            self.attach_user_identifiers(&mut click, ui, identifier_type.as_deref(), cfg, hasher);
        }

        click
    }

    fn build_click_conversion_from_payload(
        &self,
        payload: &ConversionPayload,
        resource_name: &str,
        cfg: &GoogleAdsConversionsConfig,
        hasher: &UserDataHasher,
    ) -> PreparedClickConversion {
        let mut click = PreparedClickConversion {
            conversion_action: resource_name.to_owned(),
            conversion_date_time: format_google_ads_datetime(payload.timestamp),
            currency_code: payload
                .currency
                .clone()
                .unwrap_or_else(|| cfg.default_currency.clone()),
            conversion_value: payload.value,
            order_id: payload.order_id.clone(),
            gclid: None,
            gbraid: None,
            wbraid: None,
            consent: self
                .consent_manager
                .resolve_consent(payload.consent.as_ref()),
            user_identifiers: Vec::new(),
        };

        let identifier_type = self.assign_click_identifier(
            &mut click,
            payload.gclid.as_deref(),
            payload.gbraid.as_deref(),
            payload.wbraid.as_deref(),
            cfg.click_identifiers.autocorrect,
        );

        let ui_input = UserDataInput::from(&payload.user_data);
        self.attach_user_identifiers(
            &mut click,
            &ui_input,
            identifier_type.as_deref(),
            cfg,
            hasher,
        );

        click
    }

    fn assign_click_identifier(
        &self,
        click: &mut PreparedClickConversion,
        gclid: Option<&str>,
        gbraid: Option<&str>,
        wbraid: Option<&str>,
        autocorrect: bool,
    ) -> Option<String> {
        let mut gclid_opt = gclid.filter(|s| !s.is_empty()).map(str::to_owned);
        let mut gbraid_opt = gbraid.filter(|s| !s.is_empty()).map(str::to_owned);
        let wbraid_opt = wbraid.filter(|s| !s.is_empty()).map(str::to_owned);

        if let Some(ref g) = gclid_opt
            && ClickIdentifier::looks_like_braid(g)
        {
            tracing::warn!(
                "[GoogleAdsConversions] '{g}' was supplied as a gclid but looks like a gbraid/wbraid. \
                 Google rejects these. Store a ClickIdentifier rather than click_id() so the type travels with the value."
            );
            if autocorrect {
                if gbraid_opt.is_none() {
                    gbraid_opt = Some(g.clone());
                }
                gclid_opt = None;
            }
        }

        if let Some(g) = gclid_opt {
            click.gclid = Some(g);
            return Some(ClickIdentifier::GCLID.to_owned());
        }

        if let Some(gb) = gbraid_opt {
            click.gbraid = Some(gb);
            return Some(ClickIdentifier::GBRAID.to_owned());
        }

        if let Some(wb) = wbraid_opt {
            click.wbraid = Some(wb);
            return Some(ClickIdentifier::WBRAID.to_owned());
        }

        None
    }

    fn attach_user_identifiers(
        &self,
        click: &mut PreparedClickConversion,
        user_data: &UserDataInput,
        identifier_type: Option<&str>,
        cfg: &GoogleAdsConversionsConfig,
        hasher: &UserDataHasher,
    ) {
        if !cfg.enhanced_conversions.enabled {
            return;
        }
        if user_data.email.as_deref().unwrap_or("").is_empty() && user_data.phone_value().is_none()
        {
            return;
        }

        if let Some(kind) = identifier_type
            && (kind == ClickIdentifier::GBRAID || kind == ClickIdentifier::WBRAID)
        {
            tracing::info!(
                "[GoogleAdsConversions] Enhanced-conversion identifiers omitted: Google does not accept them \
                 alongside a {kind}. The {kind} was sent on its own."
            );
            return;
        }

        let identifiers = hasher.hash_user_identifiers(user_data);
        if !identifiers.is_empty() {
            click.user_identifiers = identifiers;
        }
    }

    async fn process_batch(
        &self,
        batch_items: Vec<BatchItem>,
        validate_only: Option<bool>,
    ) -> laravel::Result<usize> {
        if batch_items.is_empty() {
            return Ok(0);
        }
        let cfg = self.live_config();
        let is_validate_only = validate_only.unwrap_or(cfg.validate_only);
        let clicks: Vec<PreparedClickConversion> =
            batch_items.iter().map(|b| b.click.clone()).collect();

        let rejected = match self
            .send_conversions_to_google(&clicks, is_validate_only, &cfg)
            .await
        {
            Ok(map) => map,
            Err(err) => {
                tracing::error!("[GoogleAdsConversions] Batch API upload error: {err}");
                for item in &batch_items {
                    let click_id = click_id_for(&item.lead_snapshot);
                    ConversionUploadFailed {
                        click_id,
                        error_message: err.to_string(),
                        conversion: item.conversion.clone(),
                    }
                    .dispatch()
                    .await?;
                }
                return Ok(0);
            }
        };

        if is_validate_only {
            let accepted = clicks.len().saturating_sub(rejected.len());
            tracing::info!(
                "[GoogleAdsConversions] Validated {accepted} conversion(s) (validate_only; nothing persisted)."
            );
            for (idx, reason) in rejected {
                if let Some(item) = batch_items.get(idx) {
                    ConversionUploadFailed {
                        click_id: click_id_for(&item.lead_snapshot),
                        error_message: reason,
                        conversion: item.conversion.clone(),
                    }
                    .dispatch()
                    .await?;
                }
            }
            return Ok(accepted);
        }

        let now_ts = Timestamp::from(laravel::now()).as_second();
        let mut leads_map: BTreeMap<i64, Lead> = BTreeMap::new();
        let mut uploaded_click_ids: Vec<String> = Vec::new();
        let mut uploaded = 0_usize;

        for (i, item) in batch_items.iter().enumerate() {
            let Some(lead_id) = item.lead_id else {
                continue;
            };
            let lead_entry = leads_map
                .entry(lead_id)
                .or_insert_with(|| item.lead_snapshot.clone());

            let click_id = click_id_for(lead_entry);

            let mut convs = lead_entry.get_conversions().to_vec();
            let Some(conv) = convs.get_mut(item.index) else {
                continue;
            };

            if let Some(error_message) = rejected.get(&i) {
                let retry_count = conv.retry_count.unwrap_or(0) + 1;
                conv.retry_count = Some(retry_count);
                conv.error = Some(error_message.clone());

                if retry_count >= cfg.max_retries {
                    conv.status = ConversionStatus::Rejected;
                    conv.rejected_at = Some(now_ts);
                    let updated_conv = conv.clone();
                    lead_entry.set_conversions(convs);

                    ConversionRejected {
                        click_id: click_id.clone(),
                        error_message: error_message.clone(),
                        conversion: updated_conv.clone(),
                        retry_count,
                    }
                    .dispatch()
                    .await?;
                    self.send_alert(
                        "rejected",
                        &click_id,
                        error_message,
                        &updated_conv,
                        retry_count,
                        &cfg,
                    )
                    .await;
                } else {
                    conv.status = ConversionStatus::Failed;
                    conv.failed_at = Some(now_ts);
                    let updated_conv = conv.clone();
                    lead_entry.set_conversions(convs);

                    ConversionUploadFailed {
                        click_id: click_id.clone(),
                        error_message: error_message.clone(),
                        conversion: updated_conv.clone(),
                    }
                    .dispatch()
                    .await?;
                    self.send_alert(
                        "failed",
                        &click_id,
                        error_message,
                        &updated_conv,
                        retry_count,
                        &cfg,
                    )
                    .await;
                }
                continue;
            }

            conv.status = ConversionStatus::Uploaded;
            conv.uploaded_at = Some(now_ts);
            lead_entry.set_conversions(convs);

            uploaded_click_ids.push(click_id);
            uploaded += 1;
        }

        for mut lead in leads_map.into_values() {
            self.store.save(&mut lead).await?;
        }

        tracing::info!("[GoogleAdsConversions] Successfully uploaded {uploaded} conversion(s).");

        if uploaded > 0 {
            let unique_ids: Vec<String> = uploaded_click_ids
                .into_iter()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            ConversionsUploaded {
                count: uploaded,
                click_ids: unique_ids,
            }
            .dispatch()
            .await?;
        }

        Ok(uploaded)
    }

    async fn send_conversions_to_google(
        &self,
        clicks: &[PreparedClickConversion],
        validate_only: bool,
        cfg: &GoogleAdsConversionsConfig,
    ) -> Result<HashMap<usize, String>> {
        if let Ok(guard) = self.stub_sender.read()
            && let Some(stub) = guard.as_ref()
        {
            return stub(clicks, validate_only);
        }

        match cfg.upload_api {
            UploadApi::GoogleAds => {
                self.upload_via_google_ads_api(clicks, validate_only, cfg)
                    .await
            }
            UploadApi::DataManager => {
                self.upload_via_data_manager(clicks, validate_only, cfg)
                    .await
            }
        }
    }

    async fn upload_via_data_manager(
        &self,
        clicks: &[PreparedClickConversion],
        validate_only: bool,
        cfg: &GoogleAdsConversionsConfig,
    ) -> Result<HashMap<usize, String>> {
        let batch_size = clicks.len();
        if batch_size == 0 {
            return Ok(HashMap::new());
        }

        let token = match self.access_token(cfg).await {
            Ok(t) => t,
            Err(err) => {
                let msg = err.to_string();
                tracing::error!("[GoogleAdsConversions] Data Manager API upload error: {msg}");
                return Ok((0..batch_size).map(|i| (i, msg.clone())).collect());
            }
        };

        let payload = self.build_data_manager_payload_with_config(clicks, validate_only, cfg);
        let response = match client::post(Self::DATA_MANAGER_INGEST_ENDPOINT)
            .token(&token)
            .accept_json()
            .timeout(30.seconds())
            .json(payload)
            .await
        {
            Ok(res) => res,
            Err(err) => {
                let msg = err.to_string();
                tracing::error!("[GoogleAdsConversions] Data Manager API upload error: {msg}");
                return Ok((0..batch_size).map(|i| (i, msg.clone())).collect());
            }
        };

        if response.successful() {
            return Ok(HashMap::new());
        }

        let parsed = parse_data_manager_error(&response);

        // Fast-fail isolation: re-send valid subset when only specific event indices violated.
        if parsed.general_errors.is_empty()
            && !parsed.event_errors.is_empty()
            && parsed.event_errors.len() < batch_size
        {
            let mut rejected = HashMap::new();
            let mut remaining_clicks = Vec::new();
            let mut remaining_orig_indexes = Vec::new();

            for (i, click) in clicks.iter().enumerate() {
                if let Some(err) = parsed.event_errors.get(&i) {
                    rejected.insert(i, err.clone());
                } else {
                    remaining_clicks.push(click.clone());
                    remaining_orig_indexes.push(i);
                }
            }

            if !remaining_clicks.is_empty() {
                let retry_payload = self.build_data_manager_payload_with_config(
                    &remaining_clicks,
                    validate_only,
                    cfg,
                );
                match client::post(Self::DATA_MANAGER_INGEST_ENDPOINT)
                    .token(&token)
                    .accept_json()
                    .timeout(30.seconds())
                    .json(retry_payload)
                    .await
                {
                    Ok(retry_res) if !retry_res.successful() => {
                        let retry_parsed = parse_data_manager_error(&retry_res);
                        for (retry_idx, orig_idx) in remaining_orig_indexes.into_iter().enumerate()
                        {
                            let msg = retry_parsed
                                .event_errors
                                .get(&retry_idx)
                                .cloned()
                                .unwrap_or_else(|| retry_parsed.summary.clone());
                            rejected.insert(orig_idx, msg);
                        }
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        for orig_idx in remaining_orig_indexes {
                            rejected.insert(orig_idx, msg.clone());
                        }
                    }
                    Ok(_) => {}
                }
            }

            tracing::error!(
                "[GoogleAdsConversions] Data Manager API rejected {} of {} conversion(s): {}",
                rejected.len(),
                batch_size,
                parsed.summary
            );

            return Ok(rejected);
        }

        let mut rejected = HashMap::with_capacity(batch_size);
        for i in 0..batch_size {
            rejected.insert(
                i,
                parsed
                    .event_errors
                    .get(&i)
                    .cloned()
                    .unwrap_or_else(|| parsed.summary.clone()),
            );
        }

        tracing::error!(
            "[GoogleAdsConversions] Data Manager API upload failed ({} of {} rejected): {}",
            rejected.len(),
            batch_size,
            parsed.summary
        );

        Ok(rejected)
    }

    async fn upload_via_google_ads_api(
        &self,
        clicks: &[PreparedClickConversion],
        validate_only: bool,
        cfg: &GoogleAdsConversionsConfig,
    ) -> Result<HashMap<usize, String>> {
        let batch_size = clicks.len();
        if batch_size == 0 {
            return Ok(HashMap::new());
        }

        let token = self.access_token(cfg).await?;
        let dev_token = cfg
            .developer_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GoogleAdsError::MissingCredentials("Missing GOOGLE_ADS_DEVELOPER_TOKEN.".to_owned())
            })?;
        let customer_id = cfg.customer_id.replace('-', "");
        if customer_id.is_empty() {
            return Err(GoogleAdsError::MissingCredentials(
                "Missing GOOGLE_ADS_CUSTOMER_ID.".to_owned(),
            ));
        }

        let conversions_json: Vec<Value> = clicks
            .iter()
            .map(|click| {
                let mut obj = json!({
                    "conversionAction": click.conversion_action,
                    "conversionDateTime": click.conversion_date_time,
                    "currencyCode": click.currency_code,
                });
                if let Some(val) = click.conversion_value {
                    obj["conversionValue"] = json!(val);
                }
                if let Some(ref order_id) = click.order_id {
                    obj["orderId"] = Value::String(order_id.clone());
                }
                if let Some(ref gclid) = click.gclid {
                    obj["gclid"] = Value::String(gclid.clone());
                }
                if let Some(ref gbraid) = click.gbraid {
                    obj["gbraid"] = Value::String(gbraid.clone());
                }
                if let Some(ref wbraid) = click.wbraid {
                    obj["wbraid"] = Value::String(wbraid.clone());
                }
                if let Some(ref consent) = click.consent {
                    let mut c = serde_json::Map::new();
                    if let Some(u) = consent.ad_user_data {
                        c.insert(
                            "adUserData".to_owned(),
                            Value::String(u.to_google_ads_str().to_owned()),
                        );
                    }
                    if let Some(p) = consent.ad_personalization {
                        c.insert(
                            "adPersonalization".to_owned(),
                            Value::String(p.to_google_ads_str().to_owned()),
                        );
                    }
                    if !c.is_empty() {
                        obj["consent"] = Value::Object(c);
                    }
                }
                if !click.user_identifiers.is_empty() {
                    let list: Vec<Value> = click
                        .user_identifiers
                        .iter()
                        .map(|ui| match ui {
                            HashedUserIdentifier::HashedEmail(h) => json!({ "hashedEmail": h }),
                            HashedUserIdentifier::HashedPhoneNumber(h) => {
                                json!({ "hashedPhoneNumber": h })
                            }
                        })
                        .collect();
                    obj["userIdentifiers"] = Value::Array(list);
                }
                obj
            })
            .collect();

        let body = json!({
            "conversions": conversions_json,
            "partialFailure": true,
            "validateOnly": validate_only,
        });

        let endpoint = format!(
            "https://googleads.googleapis.com/v23/customers/{customer_id}:uploadClickConversions"
        );
        let mut req = client::post(&endpoint)
            .token(&token)
            .accept_json()
            .header("developer-token", dev_token)
            .timeout(30.seconds());

        if let Some(ref login_id) = cfg.login_customer_id
            && !login_id.trim().is_empty()
        {
            req = req.header("login-customer-id", login_id.replace('-', ""));
        }

        let response = req
            .json(body)
            .await
            .map_err(|e| GoogleAdsError::ApiError(e.to_string()))?;

        if !response.successful() {
            let status = response.status().as_u16();
            let text = response.text();
            return Err(GoogleAdsError::ApiError(format!(
                "Google Ads API returned HTTP {status}: {text}"
            )));
        }

        let json_body: Value = response
            .json()
            .map_err(|e| GoogleAdsError::ApiError(e.to_string()))?;

        let Some(partial_failure) = json_body.get("partialFailureError") else {
            return Ok(HashMap::new());
        };

        let rejected = parse_google_ads_partial_failure(partial_failure, batch_size);
        let partial_msg = partial_failure
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Partial failure");
        tracing::error!(
            "[GoogleAdsConversions] Partial failure in batch upload ({} of {} rejected): {}",
            rejected.len(),
            batch_size,
            partial_msg
        );

        Ok(rejected)
    }

    async fn google_ads_search(
        &self,
        customer_id: &str,
        query: &str,
        cfg: &GoogleAdsConversionsConfig,
    ) -> Result<Value> {
        let token = self.access_token(cfg).await?;
        let dev_token = cfg
            .developer_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GoogleAdsError::MissingCredentials("Missing GOOGLE_ADS_DEVELOPER_TOKEN.".to_owned())
            })?;
        let cid = customer_id.replace('-', "");
        if cid.is_empty() {
            return Err(GoogleAdsError::MissingCredentials(
                "Missing GOOGLE_ADS_CUSTOMER_ID.".to_owned(),
            ));
        }

        let url = format!("https://googleads.googleapis.com/v23/customers/{cid}/googleAds:search");
        let mut req = client::post(&url)
            .token(&token)
            .accept_json()
            .header("developer-token", dev_token)
            .timeout(15.seconds());

        if let Some(ref login_id) = cfg.login_customer_id
            && !login_id.trim().is_empty()
        {
            req = req.header("login-customer-id", login_id.replace('-', ""));
        }

        let response = req
            .json(json!({ "query": query }))
            .await
            .map_err(|e| GoogleAdsError::ApiError(e.to_string()))?;

        if !response.successful() {
            let status = response.status().as_u16();
            let text = response.text();
            return Err(GoogleAdsError::ApiError(format!(
                "Google Ads API search failed (HTTP {status}): {text}"
            )));
        }

        response
            .json::<Value>()
            .map_err(|e| GoogleAdsError::ApiError(e.to_string()))
    }

    async fn access_token(&self, cfg: &GoogleAdsConversionsConfig) -> Result<String> {
        if let Ok(guard) = self.access_token.read()
            && let Some(ref tok) = *guard
            && !tok.is_empty()
        {
            return Ok(tok.clone());
        }

        let client_id = cfg
            .client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GoogleAdsError::MissingCredentials(
                    "Missing Google OAuth credentials (client_id, client_secret, or refresh_token)."
                        .to_owned(),
                )
            })?;
        let client_secret = cfg
            .client_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GoogleAdsError::MissingCredentials(
                    "Missing Google OAuth credentials (client_id, client_secret, or refresh_token)."
                        .to_owned(),
                )
            })?;
        let refresh_token = cfg
            .refresh_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GoogleAdsError::MissingCredentials(
                    "Missing Google OAuth credentials (client_id, client_secret, or refresh_token)."
                        .to_owned(),
                )
            })?;

        let response = client::post(GoogleAdsSetup::OAUTH_TOKEN_ENDPOINT)
            .timeout(15.seconds())
            .form([
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("client_secret", client_secret),
                ("refresh_token", refresh_token),
            ])
            .await
            .map_err(|e| GoogleAdsError::OAuthError(e.to_string()))?;

        let status = response.status().as_u16();
        let payload = response.json::<Value>().unwrap_or(Value::Null);

        if !response.successful() {
            let desc = payload
                .get("error_description")
                .and_then(Value::as_str)
                .or_else(|| payload.get("error").and_then(Value::as_str))
                .map(str::to_owned)
                .unwrap_or_else(|| format!("HTTP {status}"));
            return Err(GoogleAdsError::OAuthError(format!(
                "Failed to refresh Google OAuth access token: {desc}"
            )));
        }

        let token = payload
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                GoogleAdsError::OAuthError(
                    "Google OAuth token endpoint did not return an access_token.".to_owned(),
                )
            })?;

        if let Ok(mut guard) = self.access_token.write() {
            *guard = Some(token.clone());
        }

        Ok(token)
    }

    async fn mark_conversion_rejected(
        &self,
        lead: &mut Lead,
        index: usize,
        reason: &str,
        cfg: &GoogleAdsConversionsConfig,
    ) -> laravel::Result<()> {
        let mut conversions = lead.get_conversions().to_vec();
        let Some(conv) = conversions.get_mut(index) else {
            return Ok(());
        };

        let retry_count = conv.retry_count.unwrap_or(0);
        conv.status = ConversionStatus::Rejected;
        conv.rejected_at = Some(Timestamp::from(laravel::now()).as_second());
        conv.error = Some(reason.to_owned());

        let rejected_conv = conv.clone();
        lead.set_conversions(conversions);
        self.store.save(lead).await?;

        let click_id = click_id_for(lead);
        ConversionRejected {
            click_id: click_id.clone(),
            error_message: reason.to_owned(),
            conversion: rejected_conv.clone(),
            retry_count,
        }
        .dispatch()
        .await?;

        self.send_alert(
            "rejected",
            &click_id,
            reason,
            &rejected_conv,
            retry_count,
            cfg,
        )
        .await;

        Ok(())
    }

    async fn send_alert(
        &self,
        alert_type: &str,
        click_id: &str,
        error_message: &str,
        conversion: &ConversionRecord,
        retry_count: u32,
        cfg: &GoogleAdsConversionsConfig,
    ) {
        let should_alert = match alert_type {
            "rejected" => cfg.alerts.alert_on_rejected,
            "failed" => cfg.alerts.alert_on_failure,
            _ => false,
        };
        if !should_alert {
            return;
        }

        let event_name = &conversion.event;
        let customer_id = &cfg.customer_id;
        let now_ts = Timestamp::from(laravel::now());
        let iso_ts = now_ts.to_string();

        if let Some(ref webhook_url) = cfg.alerts.webhook_url
            && !webhook_url.is_empty()
        {
            let body = if webhook_url.contains("hooks.slack.com")
                || webhook_url.contains("discord.com/api/webhooks")
            {
                let color = if alert_type == "rejected" {
                    "#E53E3E"
                } else {
                    "#DD6B20"
                };
                let title = if alert_type == "rejected" {
                    format!("🚨 Google Ads Conversion Rejected ({event_name})")
                } else {
                    format!("⚠️ Google Ads Conversion Upload Failed ({event_name})")
                };

                json!({
                    "text": format!("{title}: {error_message} (Click: {click_id}, Attempt: {retry_count})"),
                    "attachments": [{
                        "color": color,
                        "title": title,
                        "fields": [
                            { "title": "Event", "value": event_name, "short": true },
                            { "title": "Customer ID", "value": customer_id, "short": true },
                            { "title": "Click ID", "value": click_id, "short": true },
                            { "title": "Attempt", "value": retry_count.to_string(), "short": true },
                            { "title": "Error", "value": error_message, "short": false },
                        ],
                        "ts": now_ts.as_second(),
                    }]
                })
            } else {
                json!({
                    "type": alert_type,
                    "event": event_name,
                    "click_id": click_id,
                    "error": error_message,
                    "retry_count": retry_count,
                    "customer_id": customer_id,
                    "timestamp": iso_ts,
                })
            };

            if let Err(err) = client::post(webhook_url)
                .timeout(5.seconds())
                .json(body)
                .await
            {
                tracing::warn!("[GoogleAdsConversions] Failed to deliver alert webhook: {err}");
            }
        }

        if let Some(ref mail_to) = cfg.alerts.mail_to
            && !mail_to.is_empty()
        {
            let mailable = ConversionAlertMail::new(
                alert_type,
                event_name,
                click_id,
                error_message,
                retry_count,
                customer_id,
            );
            if let Err(err) = mail::to(mail_to.as_str()).send(mailable).await {
                tracing::warn!("[GoogleAdsConversions] Failed to send alert email: {err}");
            }
        }
    }

    fn live_config(&self) -> GoogleAdsConversionsConfig {
        laravel::config()
            .get::<GoogleAdsConversionsConfig>()
            .cloned()
            .unwrap_or_else(|| self.config.clone())
    }
}

struct BatchItem {
    lead_id: Option<i64>,
    lead_snapshot: Lead,
    index: usize,
    conversion: ConversionRecord,
    click: PreparedClickConversion,
}

struct ParsedDataManagerError {
    summary: String,
    event_errors: HashMap<usize, String>,
    general_errors: Vec<String>,
}

fn parse_data_manager_error(response: &Response) -> ParsedDataManagerError {
    let raw_body = response.text();
    let payload = response.json::<Value>().unwrap_or(Value::Null);
    let error = payload.get("error").unwrap_or(&Value::Null);

    let base_message = error
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("HTTP {}", response.status().as_u16()));
    let status = error.get("status").and_then(Value::as_str).unwrap_or("");

    let mut event_violations: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut general_violations: Vec<String> = Vec::new();

    if let Some(details) = error.get("details").and_then(Value::as_array) {
        for detail in details {
            if let Some(reason) = detail.get("reason").and_then(Value::as_str)
                && reason != "INVALID_ARGUMENT"
            {
                general_violations.push(reason.to_owned());
            }

            if let Some(field_violations) = detail.get("fieldViolations").and_then(Value::as_array)
            {
                for violation in field_violations {
                    let field = violation.get("field").and_then(Value::as_str).unwrap_or("");
                    let desc = violation
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let reason = violation
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("");

                    let mut text = match (!desc.is_empty(), !reason.is_empty()) {
                        (true, true) => format!("{desc} [{reason}]"),
                        (true, false) => desc.to_owned(),
                        (false, true) => reason.to_owned(),
                        (false, false) => "Validation failed".to_owned(),
                    };

                    if !field.is_empty() {
                        text.push_str(&format!(" (at {field})"));
                    }

                    if let Some(caps) = EVENTS_INDEX_RE.captures(field)
                        && let Ok(idx) = caps[1].parse::<usize>()
                    {
                        event_violations.entry(idx).or_default().push(text);
                    } else {
                        general_violations.push(text);
                    }
                }
            }
        }
    }

    if raw_body.contains("ACCESS_TOKEN_SCOPE_INSUFFICIENT")
        || base_message
            .to_ascii_lowercase()
            .contains("insufficient authentication scopes")
    {
        general_violations.push(
            "OAuth token is missing the Data Manager API scope (https://www.googleapis.com/auth/datamanager). \
             Run `laravel google-ads:install --setup` to re-authorize, or set GOOGLE_ADS_UPLOAD_API=google_ads for legacy integrations."
                .to_owned(),
        );
    } else if raw_body.contains("SERVICE_DISABLED")
        || raw_body.contains("Data Manager API has not been used")
    {
        general_violations.push(
            "Enable the Google Data Manager API in Google Cloud Console: https://console.cloud.google.com/apis/library/datamanager.googleapis.com"
                .to_owned(),
        );
    }

    let mut event_errors = HashMap::new();
    for (idx, messages) in event_violations {
        event_errors.insert(idx, dedup_join(&messages));
    }

    let mut summary_parts = vec![if status.is_empty() {
        base_message
    } else {
        format!("{base_message} ({status})")
    }];

    if !general_violations.is_empty() {
        summary_parts.push(dedup_join(&general_violations));
    } else if !event_errors.is_empty() {
        let msgs: Vec<String> = event_errors.values().cloned().collect();
        summary_parts.push(dedup_join(&msgs));
    }

    ParsedDataManagerError {
        summary: summary_parts.join(": "),
        event_errors,
        general_errors: general_violations,
    }
}

fn parse_google_ads_partial_failure(
    partial_failure: &Value,
    batch_size: usize,
) -> HashMap<usize, String> {
    let mut rejected = HashMap::new();
    let mut unattributed = Vec::new();

    if let Some(details) = partial_failure.get("details").and_then(Value::as_array) {
        for detail in details {
            if let Some(errors) = detail.get("errors").and_then(Value::as_array) {
                for error in errors {
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("Partial failure")
                        .to_owned();
                    let mut matched = false;

                    if let Some(elements) = error
                        .get("location")
                        .and_then(|l| l.get("fieldPathElements"))
                        .and_then(Value::as_array)
                    {
                        for el in elements {
                            let field_name =
                                el.get("fieldName").and_then(Value::as_str).unwrap_or("");
                            if (field_name == "conversions" || field_name == "operations")
                                && let Some(idx) = el.get("index").and_then(Value::as_u64)
                                && let Ok(idx_usize) = usize::try_from(idx)
                            {
                                rejected.insert(idx_usize, message.clone());
                                matched = true;
                            }
                        }
                    }

                    if !matched {
                        tracing::error!(
                            "[GoogleAdsConversions] Unattributed partial-failure error: {message}"
                        );
                        unattributed.push(message);
                    }
                }
            }
        }
    }

    if !unattributed.is_empty() {
        let fallback = dedup_join(&unattributed);
        for i in 0..batch_size {
            rejected.entry(i).or_insert_with(|| fallback.clone());
        }
    } else if rejected.is_empty() && batch_size > 0 {
        let fallback = partial_failure
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Partial failure reported with no index details.")
            .to_owned();
        for i in 0..batch_size {
            rejected.insert(i, fallback.clone());
        }
    }

    rejected
}

fn dedup_join(items: &[String]) -> String {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for item in items {
        if seen.insert(item.clone()) {
            unique.push(item.clone());
        }
    }
    unique.join("; ")
}

fn click_id_for(lead: &Lead) -> String {
    lead.get_gclid()
        .or_else(|| lead.get_gbraid())
        .or_else(|| lead.get_wbraid())
        .unwrap_or("unknown")
        .to_owned()
}

fn format_google_ads_datetime(timestamp: i64) -> String {
    Timestamp::from_second(timestamp)
        .and_then(|ts| ts.in_tz("UTC"))
        .map(|zdt| zdt.format("%Y-%m-%d %H:%M:%S+00:00"))
        .unwrap_or_else(|_| "1970-01-01 00:00:00+00:00".to_owned())
}

fn format_rfc3339_timestamp(date_time: &str) -> String {
    let trimmed = date_time.trim();
    if let Some((date_part, rest)) = trimmed.split_once(' ') {
        format!("{date_part}T{}", rest.trim_start())
    } else {
        trimmed.to_owned()
    }
}

fn json_as_i64(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
}

fn describe_upload_error(error_opt: Option<&Value>) -> String {
    let Some(error) = error_opt else {
        return "UNKNOWN_ERROR".to_owned();
    };
    for key in [
        "collectionSizeError",
        "conversionUploadError",
        "conversionAdjustmentUploadError",
    ] {
        if let Some(val) = error.get(key).and_then(Value::as_str) {
            return val.to_owned();
        }
    }
    error.to_string()
}
