use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use crate::dto::{ConversionRecord, TrackingData};
use crate::models::Lead;

/// Boxed future returned by [`LeadStore`] methods for object-safe dynamic dispatch.
pub type BoxStoreFuture<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// Summary statistics gathered for `ad-conversions:diagnose`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeadStats {
    pub total_leads: u64,
    pub unattributable_leads: u64,
    pub misfiled_braids: u64,
}

/// Contract implemented by lead models that persist Google Ads offline conversions.
///
/// Mirrors PHP's `ElectricTomCat\GoogleAdsConversions\Contracts\HasConversions`.
pub trait HasConversions: Send + Sync {
    fn get_gclid(&self) -> Option<&str>;
    fn set_gclid(&mut self, gclid: Option<String>);

    fn get_gbraid(&self) -> Option<&str>;
    fn set_gbraid(&mut self, gbraid: Option<String>);

    fn get_wbraid(&self) -> Option<&str>;
    fn set_wbraid(&mut self, wbraid: Option<String>);

    fn get_visitor_id(&self) -> Option<&str>;
    fn set_visitor_id(&mut self, visitor_id: Option<String>);

    fn get_conversions(&self) -> &[ConversionRecord];
    fn set_conversions(&mut self, conversions: Vec<ConversionRecord>);

    fn fill_tracking_data(&mut self, data: &TrackingData);

    fn is_modified(&self) -> bool;
}

/// Pluggable persistence backend for leads and their conversion arrays.
///
/// Applications that store leads on an existing table (`users`, `orders`, etc.)
/// can either configure `GoogleAdsConversionsConfig::table` or swap a custom
/// `LeadStore` implementation in the container.
pub trait LeadStore: Send + Sync + 'static {
    /// Inspect whether a column exists on the underlying table (and cache the schema).
    fn has_column<'a>(&'a self, column: &'a str) -> BoxStoreFuture<'a, bool>;

    /// Inspect whether a column on the underlying table is nullable.
    fn column_is_nullable<'a>(&'a self, column: &'a str) -> BoxStoreFuture<'a, bool>;

    /// Clear any cached column/nullability metadata (useful in tests after schema edits).
    fn flush_column_cache(&self);

    /// Find an existing lead matching `click_id` in `gclid`, `gbraid`, or `wbraid`.
    fn find_by_click_id<'a>(&'a self, click_id: &'a str) -> BoxStoreFuture<'a, Option<Lead>>;

    /// Find the most recent lead for `visitor_id` (optionally requiring at least one click ID).
    fn find_latest_by_visitor_id<'a>(
        &'a self,
        visitor_id: &'a str,
        require_click_id: bool,
    ) -> BoxStoreFuture<'a, Option<Lead>>;

    /// Return every lead belonging to `visitor_id`.
    fn find_all_by_visitor_id<'a>(&'a self, visitor_id: &'a str) -> BoxStoreFuture<'a, Vec<Lead>>;

    /// Return all leads that currently have a non-null `conversions` payload.
    fn find_with_conversions(&self) -> BoxStoreFuture<'_, Vec<Lead>>;

    /// Return leads with non-null `conversions` filtered to specific primary keys.
    fn find_by_ids_with_conversions<'a>(&'a self, ids: &'a [i64]) -> BoxStoreFuture<'a, Vec<Lead>>;

    /// Insert or update a lead, updating its `id` and `dirty` state.
    fn save<'a>(&'a self, lead: &'a mut Lead) -> BoxStoreFuture<'a, ()>;

    /// Delete every lead belonging to `visitor_id`, returning the deleted row count.
    fn delete_by_visitor_id<'a>(&'a self, visitor_id: &'a str) -> BoxStoreFuture<'a, u64>;

    /// Prune leads older than `retention_days`, preserving rows with pending/failed
    /// conversions unless `prune_pending` is `true`.
    fn prune_expired(&self, retention_days: u64, prune_pending: bool) -> BoxStoreFuture<'_, u64>;

    /// Aggregate diagnostic counts for leads created since `since_epoch`.
    fn diagnostic_stats_since(&self, since_epoch: i64) -> BoxStoreFuture<'_, LeadStats>;

    /// Expose raw schema columns map (`lowercase_name -> nullable`) when available.
    fn columns_snapshot(&self) -> BoxStoreFuture<'_, HashMap<String, bool>>;
}
