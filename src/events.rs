use laravel::event::Event;

use crate::dto::ConversionRecord;

/// Dispatched whenever a conversion is buffered in cache via `GoogleAdsConversions::record`.
#[derive(Debug, Clone, Event)]
pub struct ConversionRecorded {
    /// Click identifier or `visitor:<id>` buffer key.
    pub click_id: String,
    /// The recorded conversion payload.
    pub conversion: ConversionRecord,
}

/// Dispatched after `GoogleAdsConversions::sync_to_database` flushes buffered leads to storage.
#[derive(Debug, Clone, Event)]
pub struct ConversionsSynced {
    /// Click identifiers / visitor keys whose buffers were persisted.
    pub synced_click_ids: Vec<String>,
}

/// Dispatched when a batch of conversions is uploaded to Google.
#[derive(Debug, Clone, Event)]
pub struct ConversionsUploaded {
    /// Number of uploaded conversions.
    pub count: usize,
    /// Unique click identifiers included in the upload.
    pub click_ids: Vec<String>,
}

/// Dispatched when a conversion upload attempt fails (before reaching `max_retries`).
#[derive(Debug, Clone, Event)]
pub struct ConversionUploadFailed {
    /// Lead click identifier.
    pub click_id: String,
    /// Error reason reported by Google or the transport.
    pub error_message: String,
    /// The conversion record that failed.
    pub conversion: ConversionRecord,
}

/// Dispatched when a conversion is permanently rejected (exceeded `max_retries` or 90-day window).
#[derive(Debug, Clone, Event)]
pub struct ConversionRejected {
    /// Lead click identifier.
    pub click_id: String,
    /// Permanent rejection reason.
    pub error_message: String,
    /// The rejected conversion record.
    pub conversion: ConversionRecord,
    /// Total retry attempts performed.
    pub retry_count: u32,
}
