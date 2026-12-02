//! Drop-in offline conversion tracking for Laravel for Rust.
//!
//! Captures Google Ads click identifiers (`gclid`, `gbraid`, `wbraid`), buffers
//! conversions in cache behind sharded dirty buckets and atomic locks, syncs them
//! to the database, and uploads them to the Google Data Manager API (or legacy
//! Google Ads API).

pub mod commands;
pub mod config;
pub mod contracts;
pub mod dto;
pub mod error;
pub mod events;
pub mod http;
pub mod jobs;
pub mod mail;
pub mod models;
pub mod provider;
pub mod support;
pub mod testing;
pub mod tracker;
pub mod uploader;
pub mod views;

pub use config::{
    AlertConfig, ClickIdentifiersConfig, ConsentConfig, CookieConfig, CookieConsentStrategy,
    CookieSameSite, EnhancedConversionsConfig, EventConfig, GoogleAdsConversionsConfig,
    PrivacyConfig, RouteConfig, SessionKeysConfig, UnknownConsentFallback, UploadApi,
};
pub use contracts::{HasConversions, LeadStats, LeadStore};
pub use dto::{
    ConversionPayload, ConversionRecord, ConversionStatus, TrackingData, UserDataPayload,
};
pub use error::{GoogleAdsError, Result};
pub use events::{
    ConversionRecorded, ConversionRejected, ConversionUploadFailed, ConversionsSynced,
    ConversionsUploaded,
};
pub use http::{CaptureGclid, track_conversion};
pub use jobs::UploadPendingConversions;
pub use mail::ConversionAlertMail;
pub use models::{DatabaseLeadStore, Lead};
pub use provider::GoogleAdsConversionsServiceProvider;
pub use support::{
    ClickIdentifier, ClickIdentifierKind, ConsentInput, ConsentManager, ConsentSignal,
    ConsentStatus, EventResolver, GoogleAdsSetup, HashedUserIdentifier, TokenExchangeResult,
    UserDataHasher, UserDataInput,
};
pub use testing::{FakeRecordedConversion, GoogleAdsConversionsFake};
pub use tracker::{GoogleAdsConversions, RecordConversion};
pub use uploader::{
    ConversionUploader, DiagnosticAlert, DiagnosticRow, PreparedClickConversion,
    ProbeAccountResult, UploadDiagnosticsResult, UploadPayloadsResult,
};
