use std::collections::HashSet;
use std::sync::Arc;

use laravel::cache::{self, LockTimeout};
use laravel::http::Request;
use laravel::time::{Timestamp, ToSpan};

use crate::config::GoogleAdsConversionsConfig;
use crate::contracts::{HasConversions, LeadStore};
use crate::dto::{ConversionRecord, ConversionStatus, TrackingData};
use crate::events::{ConversionRecorded, ConversionsSynced};
use crate::models::{DatabaseLeadStore, Lead};
use crate::support::{ClickIdentifier, ConsentInput, EventResolver, UserDataHasher, UserDataInput};
use crate::testing::{FakeRecordedConversion, GoogleAdsConversionsFake};

/// Fluent parameters for recording an offline conversion via [`GoogleAdsConversions::record`].
#[derive(Debug, Clone)]
pub struct RecordConversion {
    pub event_name: String,
    pub value: Option<f64>,
    pub currency: Option<String>,
    pub gclid: Option<String>,
    pub gbraid: Option<String>,
    pub wbraid: Option<String>,
    pub click_identifier: Option<ClickIdentifier>,
    pub order_id: Option<String>,
    pub conversion_timestamp: Option<i64>,
    pub consent: Option<ConsentInput>,
    pub user_identifiers: UserDataInput,
    pub request_gclid: Option<String>,
    pub request_gbraid: Option<String>,
    pub request_wbraid: Option<String>,
    pub request_visitor_id: Option<String>,
}

impl RecordConversion {
    /// Start building a conversion event with the given event name.
    #[must_use]
    pub fn new(event_name: impl Into<String>) -> Self {
        Self {
            event_name: event_name.into(),
            value: None,
            currency: None,
            gclid: None,
            gbraid: None,
            wbraid: None,
            click_identifier: None,
            order_id: None,
            conversion_timestamp: None,
            consent: None,
            user_identifiers: UserDataInput::default(),
            request_gclid: None,
            request_gbraid: None,
            request_wbraid: None,
            request_visitor_id: None,
        }
    }

    #[must_use]
    pub fn value(mut self, value: f64) -> Self {
        self.value = Some(value);
        self
    }

    #[must_use]
    pub fn maybe_value(mut self, value: Option<f64>) -> Self {
        self.value = value;
        self
    }

    #[must_use]
    pub fn currency(mut self, currency: impl Into<String>) -> Self {
        self.currency = Some(currency.into());
        self
    }

    #[must_use]
    pub fn maybe_currency(mut self, currency: Option<impl Into<String>>) -> Self {
        self.currency = currency.map(Into::into);
        self
    }

    #[must_use]
    pub fn gclid(mut self, gclid: impl Into<String>) -> Self {
        self.gclid = Some(gclid.into());
        self
    }

    #[must_use]
    pub fn maybe_gclid(mut self, gclid: Option<impl Into<String>>) -> Self {
        self.gclid = gclid.map(Into::into);
        self
    }

    #[must_use]
    pub fn gbraid(mut self, gbraid: impl Into<String>) -> Self {
        self.gbraid = Some(gbraid.into());
        self
    }

    #[must_use]
    pub fn maybe_gbraid(mut self, gbraid: Option<impl Into<String>>) -> Self {
        self.gbraid = gbraid.map(Into::into);
        self
    }

    #[must_use]
    pub fn wbraid(mut self, wbraid: impl Into<String>) -> Self {
        self.wbraid = Some(wbraid.into());
        self
    }

    #[must_use]
    pub fn maybe_wbraid(mut self, wbraid: Option<impl Into<String>>) -> Self {
        self.wbraid = wbraid.map(Into::into);
        self
    }

    #[must_use]
    pub fn click_identifier(mut self, identifier: ClickIdentifier) -> Self {
        self.click_identifier = Some(identifier);
        self
    }

    #[must_use]
    pub fn order_id(mut self, order_id: impl Into<String>) -> Self {
        self.order_id = Some(order_id.into());
        self
    }

    #[must_use]
    pub fn maybe_order_id(mut self, order_id: Option<impl Into<String>>) -> Self {
        self.order_id = order_id.map(Into::into);
        self
    }

    #[must_use]
    pub fn conversion_timestamp(mut self, timestamp: i64) -> Self {
        self.conversion_timestamp = Some(timestamp);
        self
    }

    #[must_use]
    pub fn consent(mut self, consent: impl Into<ConsentInput>) -> Self {
        self.consent = Some(consent.into());
        self
    }

    #[must_use]
    pub fn user_identifiers(mut self, user_identifiers: UserDataInput) -> Self {
        self.user_identifiers = user_identifiers;
        self
    }

    /// Populate request-derived fallback click identifiers / visitor ID.
    pub async fn with_request(mut self, request: &Request, tracker: &GoogleAdsConversions) -> Self {
        if let Some(ident) = tracker.click_identifier(request).await {
            match ident.kind {
                crate::support::ClickIdentifierKind::Gclid => {
                    self.request_gclid = Some(ident.value);
                }
                crate::support::ClickIdentifierKind::Gbraid => {
                    self.request_gbraid = Some(ident.value);
                }
                crate::support::ClickIdentifierKind::Wbraid => {
                    self.request_wbraid = Some(ident.value);
                }
            }
        }
        self.request_visitor_id = tracker.current_visitor_id(request);
        self
    }
}

#[derive(Clone)]
enum Mode {
    Live {
        config: Arc<GoogleAdsConversionsConfig>,
        events: EventResolver,
        hasher: UserDataHasher,
        store: Arc<dyn LeadStore>,
    },
    Fake(GoogleAdsConversionsFake),
}

/// Main entry point for resolving click identifiers, buffering conversions in cache,
/// syncing them to the database, and GDPR visitor erasure.
#[derive(Clone)]
pub struct GoogleAdsConversions {
    mode: Mode,
}

impl std::fmt::Debug for GoogleAdsConversions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.mode {
            Mode::Live { config, .. } => f
                .debug_struct("GoogleAdsConversions")
                .field("mode", &"Live")
                .field("table", &config.table)
                .finish_non_exhaustive(),
            Mode::Fake(fake) => f
                .debug_struct("GoogleAdsConversions")
                .field("mode", &"Fake")
                .field("fake", fake)
                .finish(),
        }
    }
}

impl GoogleAdsConversions {
    pub const CACHE_PREFIX: &'static str = "google_ads_pending_conversions:";
    pub const LEAD_DATA_PREFIX: &'static str = "google_ads_pending_lead_data:";
    /// Legacy single-key dirty set (drained by `sync_to_database`).
    pub const DIRTY_SET_KEY: &'static str = "google_ads_dirty_leads";
    pub const DIRTY_BUCKET_PREFIX: &'static str = "google_ads_dirty_leads:";
    pub const DIRTY_BUCKETS: u32 = 16;
    pub const VISITOR_KEY_PREFIX: &'static str = "visitor:";
    pub const BUFFER_TTL_DAYS: i64 = 2;
    const LOCK_TTL_SECS: i64 = 5;
    const LOCK_WAIT_SECS: i64 = 3;

    /// Construct a live tracker service backed by the given config and store.
    #[must_use]
    pub fn new(
        config: GoogleAdsConversionsConfig,
        events: EventResolver,
        hasher: UserDataHasher,
        store: Arc<dyn LeadStore>,
    ) -> Self {
        Self {
            mode: Mode::Live {
                config: Arc::new(config),
                events,
                hasher,
                store,
            },
        }
    }

    /// Construct a live tracker using default `DatabaseLeadStore`.
    #[must_use]
    pub fn from_config(config: GoogleAdsConversionsConfig) -> Self {
        let events = EventResolver::from_config(&config);
        let hasher = UserDataHasher::from_config(&config);
        let store: Arc<dyn LeadStore> = Arc::new(DatabaseLeadStore::from_config(&config));
        Self::new(config, events, hasher, store)
    }

    /// Create a fake tracker for tests (`app.swap(GoogleAdsConversions::fake())`).
    #[must_use]
    pub fn fake() -> Self {
        Self {
            mode: Mode::Fake(GoogleAdsConversionsFake::default()),
        }
    }

    /// Create a fake tracker with explicit initial click identifiers.
    #[must_use]
    pub fn fake_with(
        fake_gclid: Option<String>,
        fake_gbraid: Option<String>,
        fake_wbraid: Option<String>,
    ) -> Self {
        Self {
            mode: Mode::Fake(GoogleAdsConversionsFake::new(
                fake_gclid,
                fake_gbraid,
                fake_wbraid,
            )),
        }
    }

    /// Access the underlying fake if this instance was constructed with `fake()`.
    #[must_use]
    pub fn as_fake(&self) -> Option<&GoogleAdsConversionsFake> {
        match &self.mode {
            Mode::Fake(fake) => Some(fake),
            Mode::Live { .. } => None,
        }
    }

    /// All cookie names used by the package (for `EncryptCookies::except`).
    #[must_use]
    pub fn cookie_names(&self) -> Vec<String> {
        match &self.mode {
            Mode::Live { config, .. } => config.cookie_names(),
            Mode::Fake(_) => GoogleAdsConversionsConfig::default_cookie_names(),
        }
    }

    /// Default cookie names used by the package without requiring a booted app.
    #[must_use]
    pub fn default_cookie_names() -> Vec<String> {
        GoogleAdsConversionsConfig::default_cookie_names()
    }

    /// Resolve the current visitor's `gclid` from session, cookie, or stored visitor history.
    pub async fn gclid(&self, request: &Request) -> Option<String> {
        match &self.mode {
            Mode::Fake(fake) => fake.gclid(),
            Mode::Live { .. } => self.resolve_identifier(request, "gclid").await,
        }
    }

    /// Resolve the current visitor's `gbraid` from session, cookie, or stored visitor history.
    pub async fn gbraid(&self, request: &Request) -> Option<String> {
        match &self.mode {
            Mode::Fake(fake) => fake.gbraid(),
            Mode::Live { .. } => self.resolve_identifier(request, "gbraid").await,
        }
    }

    /// Resolve the current visitor's `wbraid` from session, cookie, or stored visitor history.
    pub async fn wbraid(&self, request: &Request) -> Option<String> {
        match &self.mode {
            Mode::Fake(fake) => fake.wbraid(),
            Mode::Live { .. } => self.resolve_identifier(request, "wbraid").await,
        }
    }

    /// Any resolved click identifier as an opaque string.
    pub async fn click_id(&self, request: &Request) -> Option<String> {
        self.click_identifier(request).await.map(|c| c.value)
    }

    /// Any resolved click identifier carrying its type (`gclid`, `gbraid`, or `wbraid`).
    pub async fn click_identifier(&self, request: &Request) -> Option<ClickIdentifier> {
        if let Mode::Fake(fake) = &self.mode {
            return fake.click_identifier();
        }

        if let Some(gclid) = self.gclid(request).await {
            return Some(ClickIdentifier::gclid(gclid));
        }
        if let Some(gbraid) = self.gbraid(request).await {
            return Some(ClickIdentifier::gbraid(gbraid));
        }
        if let Some(wbraid) = self.wbraid(request).await {
            return Some(ClickIdentifier::wbraid(wbraid));
        }
        None
    }

    /// Whether the visitor has any click attribution (`gclid`, `gbraid`, `wbraid`, or visitor history).
    pub async fn has_attribution(&self, request: &Request) -> bool {
        self.click_identifier(request).await.is_some()
    }

    /// Flush cached column metadata (useful in tests after schema modifications).
    pub fn forget_gclid(&self) {
        match &self.mode {
            Mode::Fake(fake) => fake.forget_gclid(),
            Mode::Live { store, .. } => store.flush_column_cache(),
        }
    }

    /// Convenience shortcut to record an event directly from an HTTP request.
    pub async fn record_from_request(
        &self,
        request: &Request,
        event_name: impl Into<String>,
        value: Option<f64>,
        currency: Option<&str>,
    ) -> laravel::Result<bool> {
        let mut params = RecordConversion::new(event_name)
            .maybe_value(value)
            .maybe_currency(currency);
        params = params.with_request(request, self).await;
        self.record(params).await
    }

    /// Record a conversion event into the cache buffer.
    ///
    /// Returns `Ok(false)` when the conversion cannot be attributed to any click
    /// identifier or Enhanced Conversions fallback (`visitor:<id>` + user identifiers).
    pub async fn record(&self, mut input: RecordConversion) -> laravel::Result<bool> {
        if let Some(ident) = input.click_identifier.take() {
            let (g, gb, wb) = ident.to_arguments();
            if input.gclid.is_none() {
                input.gclid = g;
            }
            if input.gbraid.is_none() {
                input.gbraid = gb;
            }
            if input.wbraid.is_none() {
                input.wbraid = wb;
            }
        }

        match &self.mode {
            Mode::Fake(fake) => {
                fake.record_raw(
                    input.event_name,
                    input.value,
                    input.currency,
                    input.gclid.or(input.request_gclid),
                    input.gbraid.or(input.request_gbraid),
                    input.wbraid.or(input.request_wbraid),
                    input.order_id,
                    input.conversion_timestamp,
                    input.consent,
                    input.user_identifiers,
                );
                Ok(true)
            }
            Mode::Live {
                config,
                events,
                hasher,
                ..
            } => {
                let live_config = self.live_config(config);
                let live_events = EventResolver::from_config(&live_config);
                let live_hasher = UserDataHasher::from_config(&live_config);
                let _ = (events, hasher);

                let enhanced_enabled = live_config.enhanced_conversions.enabled;
                let has_identifiers = enhanced_enabled
                    && !live_hasher
                        .hash_user_identifiers(&input.user_identifiers)
                        .is_empty();

                let gclid =
                    non_empty_opt(input.gclid).or_else(|| non_empty_opt(input.request_gclid));
                let gbraid =
                    non_empty_opt(input.gbraid).or_else(|| non_empty_opt(input.request_gbraid));
                let wbraid =
                    non_empty_opt(input.wbraid).or_else(|| non_empty_opt(input.request_wbraid));

                let resolved_click_id = gclid
                    .as_ref()
                    .or(gbraid.as_ref())
                    .or(wbraid.as_ref())
                    .cloned();

                let (buffer_key, identifier_only) = if let Some(key) = resolved_click_id {
                    (key, false)
                } else if has_identifiers {
                    if let Some(visitor_id) = non_empty_opt(input.request_visitor_id) {
                        (format!("{}{}", Self::VISITOR_KEY_PREFIX, visitor_id), true)
                    } else {
                        tracing::warn!(
                            "[GoogleAdsConversions] Failed to record '{}': no GCLID, GBRAID, or WBRAID found in \
                             override, session, cookie, or visitor history, and no visitor_id for hashed identifiers.",
                            input.event_name
                        );
                        return Ok(false);
                    }
                } else {
                    tracing::warn!(
                        "[GoogleAdsConversions] Failed to record '{}': no GCLID, GBRAID, or WBRAID found in \
                         override, session, cookie, or visitor history, and no hashed user identifiers to fall back on.",
                        input.event_name
                    );
                    return Ok(false);
                };

                let resolved_value = live_events.value(&input.event_name, input.value);
                let resolved_currency =
                    live_events.currency(&input.event_name, input.currency.as_deref());
                let timestamp = input
                    .conversion_timestamp
                    .unwrap_or_else(|| Timestamp::from(laravel::now()).as_second());

                let entry = ConversionRecord {
                    event: input.event_name,
                    timestamp,
                    value: resolved_value,
                    currency: resolved_currency,
                    status: ConversionStatus::Pending,
                    gclid,
                    gbraid,
                    wbraid,
                    order_id: non_empty_opt(input.order_id),
                    identifier_only,
                    consent: input.consent,
                    user_identifiers: if enhanced_enabled
                        && (has_identifiers
                            || input.user_identifiers.email.is_some()
                            || input.user_identifiers.phone_value().is_some())
                    {
                        Some(input.user_identifiers)
                    } else {
                        None
                    },
                    retry_count: None,
                    error: None,
                    uploaded_at: None,
                    failed_at: None,
                    rejected_at: None,
                };

                self.push_to_cache(&buffer_key, &entry).await?;

                ConversionRecorded {
                    click_id: buffer_key,
                    conversion: entry,
                }
                .dispatch()
                .await?;

                Ok(true)
            }
        }
    }

    /// Buffer visitor tracking data in cache for the next `sync_to_database` pass.
    pub async fn buffer_lead_data(
        &self,
        click_id: &str,
        data: &TrackingData,
    ) -> laravel::Result<()> {
        if matches!(self.mode, Mode::Fake(_)) {
            return Ok(());
        }

        let key = format!("{}{}", Self::LEAD_DATA_PREFIX, click_id);
        cache::put(&key, data, Self::BUFFER_TTL_DAYS.days()).await?;
        self.mark_dirty(click_id).await?;
        Ok(())
    }

    /// Every click identifier (or `visitor:` key) currently awaiting a flush to the database.
    pub async fn pending_click_ids(&self) -> laravel::Result<Vec<String>> {
        if matches!(self.mode, Mode::Fake(_)) {
            return Ok(Vec::new());
        }

        let mut seen = HashSet::new();
        let mut keys = Vec::new();

        for bucket in 0..Self::DIRTY_BUCKETS {
            let bucket_key = format!("{}{}", Self::DIRTY_BUCKET_PREFIX, bucket);
            if let Some(entries) = cache::get::<Vec<String>>(&bucket_key).await? {
                for id in entries {
                    if seen.insert(id.clone()) {
                        keys.push(id);
                    }
                }
            }
        }

        // Drain anything left behind by a pre-sharding release.
        if let Some(legacy) = cache::get::<Vec<String>>(Self::DIRTY_SET_KEY).await? {
            for id in legacy {
                if seen.insert(id.clone()) {
                    keys.push(id);
                }
            }
        }

        Ok(keys)
    }

    /// Flush the cache buffer to the database, creating or updating one lead per dirty key.
    pub async fn sync_to_database(&self) -> laravel::Result<()> {
        let Mode::Live { store, .. } = &self.mode else {
            return Ok(());
        };

        let pending = self.pending_click_ids().await?;
        if pending.is_empty() {
            return Ok(());
        }

        let mut synced = Vec::new();
        let mut failed = 0_usize;

        for click_id in &pending {
            match self.sync_one(click_id, store.as_ref()).await {
                Ok(()) => synced.push(click_id.clone()),
                Err(err) => {
                    failed += 1;
                    tracing::error!(
                        "[GoogleAdsConversions] Failed to sync click ID '{click_id}': {err}"
                    );
                }
            }
        }

        for click_id in &synced {
            self.clear_dirty(click_id).await?;
        }

        let mut msg = format!(
            "[GoogleAdsConversions] Synced {} leads/conversions to database.",
            synced.len()
        );
        if failed > 0 {
            msg.push_str(&format!(
                " {failed} left buffered for the next run after errors."
            ));
        }
        tracing::info!("{msg}");

        ConversionsSynced {
            synced_click_ids: synced,
        }
        .dispatch()
        .await?;

        Ok(())
    }

    /// GDPR Right to Erasure: permanently delete all leads and cached buffers for `visitor_id`.
    pub async fn forget_visitor(&self, visitor_id: &str) -> laravel::Result<u64> {
        let Mode::Live { store, .. } = &self.mode else {
            return Ok(0);
        };

        let leads = store.find_all_by_visitor_id(visitor_id).await?;
        let mut buffer_keys = vec![format!("{}{}", Self::VISITOR_KEY_PREFIX, visitor_id)];

        for lead in &leads {
            for cid in [lead.get_gclid(), lead.get_gbraid(), lead.get_wbraid()]
                .into_iter()
                .flatten()
            {
                if !cid.is_empty() {
                    buffer_keys.push(cid.to_owned());
                }
            }
        }

        let unique_keys: HashSet<String> = buffer_keys.into_iter().collect();
        for key in unique_keys {
            cache::forget(&format!("{}{}", Self::CACHE_PREFIX, key)).await?;
            cache::forget(&format!("{}{}", Self::LEAD_DATA_PREFIX, key)).await?;
            self.clear_dirty(&key).await?;
        }

        store.delete_by_visitor_id(visitor_id).await
    }

    /// Check whether the underlying table has `column`.
    pub async fn model_has_column(&self, column: &str) -> laravel::Result<bool> {
        match &self.mode {
            Mode::Live { store, .. } => store.has_column(column).await,
            Mode::Fake(_) => Ok(true),
        }
    }

    /// Check whether `column` on the underlying table is nullable.
    pub async fn model_column_is_nullable(&self, column: &str) -> laravel::Result<bool> {
        match &self.mode {
            Mode::Live { store, .. } => store.column_is_nullable(column).await,
            Mode::Fake(_) => Ok(true),
        }
    }

    /// Current visitor ID cookie on the request, if any.
    #[must_use]
    pub fn current_visitor_id(&self, request: &Request) -> Option<String> {
        let cookie_name = match &self.mode {
            Mode::Live { config, .. } => self.live_config(config).cookies.visitor_id,
            Mode::Fake(_) => GoogleAdsConversionsConfig::default().cookies.visitor_id,
        };
        request
            .cookie(&cookie_name)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    async fn sync_one(&self, click_id: &str, store: &dyn LeadStore) -> laravel::Result<()> {
        let lead_data_key = format!("{}{}", Self::LEAD_DATA_PREFIX, click_id);
        let cache_key = format!("{}{}", Self::CACHE_PREFIX, click_id);

        let mut lead_data = cache::get::<TrackingData>(&lead_data_key).await?;
        let cached = cache::get::<Vec<ConversionRecord>>(&cache_key).await?;

        let is_visitor_key = click_id.starts_with(Self::VISITOR_KEY_PREFIX);
        let has_gclid = store.has_column("gclid").await?;
        let has_gbraid = store.has_column("gbraid").await?;
        let has_wbraid = store.has_column("wbraid").await?;

        let existing = if is_visitor_key {
            let vid = &click_id[Self::VISITOR_KEY_PREFIX.len()..];
            store.find_latest_by_visitor_id(vid, false).await?
        } else {
            store.find_by_click_id(click_id).await?
        };

        let mut lead = if let Some(found) = existing {
            found
        } else {
            let mut new_lead = Lead::new();
            if is_visitor_key {
                let vid = &click_id[Self::VISITOR_KEY_PREFIX.len()..];
                new_lead.set_visitor_id(Some(vid.to_owned()));
            } else {
                let id_type = identifier_type_for(
                    click_id,
                    lead_data.as_ref(),
                    cached.as_deref().unwrap_or(&[]),
                );
                let gclid_nullable = !has_gclid || store.column_is_nullable("gclid").await?;

                match id_type {
                    ClickIdentifier::GBRAID if has_gbraid => {
                        new_lead.set_gbraid(Some(click_id.to_owned()));
                        if !gclid_nullable {
                            new_lead.set_gclid(Some(click_id.to_owned()));
                        }
                    }
                    ClickIdentifier::WBRAID if has_wbraid => {
                        new_lead.set_wbraid(Some(click_id.to_owned()));
                        if !gclid_nullable {
                            new_lead.set_gclid(Some(click_id.to_owned()));
                        }
                    }
                    _ => {
                        new_lead.set_gclid(Some(click_id.to_owned()));
                    }
                }
            }
            new_lead
        };

        if let Some(ref mut data) = lead_data {
            if !has_gbraid {
                data.gbraid = None;
            }
            if !has_wbraid {
                data.wbraid = None;
            }
            lead.fill_tracking_data(data);
        }

        if let Some(ref entries) = cached
            && !entries.is_empty()
        {
            let mut merged = lead.get_conversions().to_vec();
            for entry in entries {
                let duplicate = merged.iter().any(|existing_item| {
                    existing_item.event == entry.event
                        && existing_item.timestamp == entry.timestamp
                        && existing_item.order_id == entry.order_id
                });
                if !duplicate {
                    merged.push(entry.clone());
                }
            }
            lead.set_conversions(merged);
        }

        if lead.is_modified() {
            store.save(&mut lead).await?;
        }

        cache::forget(&lead_data_key).await?;
        cache::forget(&cache_key).await?;

        Ok(())
    }

    /// Resolve `(gclid, gbraid, wbraid)` for the current request using at most one
    /// visitor-history database query when session/cookie lookups miss.
    pub async fn resolve_all_identifiers(
        &self,
        request: &Request,
    ) -> (Option<String>, Option<String>, Option<String>) {
        if let Mode::Fake(fake) = &self.mode {
            return (fake.gclid(), fake.gbraid(), fake.wbraid());
        }

        let Mode::Live { config, store, .. } = &self.mode else {
            return (None, None, None);
        };

        let live_config = self.live_config(config);
        let mut gclid = session_or_cookie(
            request,
            &live_config.session_keys.gclid,
            &live_config.cookies.gclid,
        );
        let mut gbraid = session_or_cookie(
            request,
            &live_config.session_keys.gbraid,
            &live_config.cookies.gbraid,
        );
        let mut wbraid = session_or_cookie(
            request,
            &live_config.session_keys.wbraid,
            &live_config.cookies.wbraid,
        );

        if (gclid.is_none() || gbraid.is_none() || wbraid.is_none())
            && let Some(visitor_id) = self.current_visitor_id(request)
            && let Ok(Some(lead)) = store.find_latest_by_visitor_id(&visitor_id, true).await
        {
            gclid = gclid.or(lead.gclid);
            gbraid = gbraid.or(lead.gbraid);
            wbraid = wbraid.or(lead.wbraid);
        }

        (gclid, gbraid, wbraid)
    }

    async fn resolve_identifier(&self, request: &Request, kind: &str) -> Option<String> {
        let Mode::Live { config, store, .. } = &self.mode else {
            return None;
        };

        let live_config = self.live_config(config);
        let (session_key, cookie_key) = match kind {
            "gbraid" => (
                live_config.session_keys.gbraid.as_str(),
                live_config.cookies.gbraid.as_str(),
            ),
            "wbraid" => (
                live_config.session_keys.wbraid.as_str(),
                live_config.cookies.wbraid.as_str(),
            ),
            _ => (
                live_config.session_keys.gclid.as_str(),
                live_config.cookies.gclid.as_str(),
            ),
        };

        if let Ok(session) = request.session()
            && let Some(val) = session.get::<String>(session_key)
            && !val.is_empty()
        {
            return Some(val);
        }

        if let Some(val) = request.cookie(cookie_key)
            && !val.is_empty()
        {
            return Some(val);
        }

        let visitor_id = self.current_visitor_id(request)?;
        let lead = store
            .find_latest_by_visitor_id(&visitor_id, true)
            .await
            .ok()??;

        match kind {
            "gbraid" => lead.gbraid,
            "wbraid" => lead.wbraid,
            _ => lead.gclid,
        }
    }

    async fn push_to_cache(&self, click_id: &str, entry: &ConversionRecord) -> laravel::Result<()> {
        let key = format!("{}{}", Self::CACHE_PREFIX, click_id);
        let entry_clone = entry.clone();

        self.mutate_cache_vec(&key, move |mut pending: Vec<ConversionRecord>| {
            pending.push(entry_clone);
            pending
        })
        .await?;

        self.mark_dirty(click_id).await?;
        tracing::info!(
            "[GoogleAdsConversions] Cached conversion '{}' for click ID '{}'",
            entry.event,
            click_id
        );
        Ok(())
    }

    async fn mark_dirty(&self, click_id: &str) -> laravel::Result<()> {
        let bucket_key = dirty_bucket_key(click_id);
        let id = click_id.to_owned();
        self.mutate_cache_vec(&bucket_key, move |mut dirty: Vec<String>| {
            if !dirty.contains(&id) {
                dirty.push(id);
            }
            dirty
        })
        .await
    }

    async fn clear_dirty(&self, click_id: &str) -> laravel::Result<()> {
        let bucket_key = dirty_bucket_key(click_id);
        let id1 = click_id.to_owned();
        self.mutate_cache_vec(&bucket_key, move |dirty: Vec<String>| {
            dirty.into_iter().filter(|x| x != &id1).collect()
        })
        .await?;

        let id2 = click_id.to_owned();
        self.mutate_cache_vec(Self::DIRTY_SET_KEY, move |dirty: Vec<String>| {
            dirty.into_iter().filter(|x| x != &id2).collect()
        })
        .await
    }

    async fn mutate_cache_vec<T, F>(&self, key: &str, mutator: F) -> laravel::Result<()>
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
        F: FnOnce(Vec<T>) -> Vec<T> + Send + 'static,
    {
        let lock_key = format!("lock:{key}");
        let owned_key = key.to_owned();

        let lock = match cache::lock(&lock_key, Self::LOCK_TTL_SECS.seconds()) {
            Ok(lock) => lock,
            Err(_) => {
                // Store does not support locks; mutate directly.
                let current = cache::get::<Vec<T>>(&owned_key).await?.unwrap_or_default();
                let next = mutator(current);
                if next.is_empty() {
                    cache::forget(&owned_key).await?;
                } else {
                    cache::put(&owned_key, &next, Self::BUFFER_TTL_DAYS.days()).await?;
                }
                return Ok(());
            }
        };

        let key_for_lock = owned_key.clone();
        // Wrap mutator in Option so FnOnce works inside FnMut/async closure if needed.
        let mut mutator_opt = Some(mutator);

        let result = lock
            .block(Self::LOCK_WAIT_SECS.seconds())
            .get(async || {
                let current = cache::get::<Vec<T>>(&key_for_lock)
                    .await?
                    .unwrap_or_default();
                let mutator_fn = mutator_opt.take().expect("lock closure runs once");
                let next = mutator_fn(current);
                if next.is_empty() {
                    cache::forget(&key_for_lock).await?;
                } else {
                    cache::put(&key_for_lock, &next, Self::BUFFER_TTL_DAYS.days()).await?;
                }
                Ok(())
            })
            .await;

        match result {
            Ok(_) => Ok(()),
            Err(err) if err.is::<LockTimeout>() => {
                tracing::warn!(
                    "[GoogleAdsConversions] Timed out waiting on buffer lock for '{owned_key}'; writing unguarded."
                );
                if let Some(mutator_fn) = mutator_opt.take() {
                    let current = cache::get::<Vec<T>>(&owned_key).await?.unwrap_or_default();
                    let next = mutator_fn(current);
                    if next.is_empty() {
                        cache::forget(&owned_key).await?;
                    } else {
                        cache::put(&owned_key, &next, Self::BUFFER_TTL_DAYS.days()).await?;
                    }
                }
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    fn live_config(&self, fallback: &GoogleAdsConversionsConfig) -> GoogleAdsConversionsConfig {
        laravel::config()
            .get::<GoogleAdsConversionsConfig>()
            .cloned()
            .unwrap_or_else(|| fallback.clone())
    }
}

/// Expose recorded conversion assertion shortcut directly on `GoogleAdsConversions` when faked.
impl GoogleAdsConversions {
    /// Assert a conversion was recorded on a faked tracker.
    #[track_caller]
    pub fn assert_recorded(&self, event_name: &str, value: Option<f64>) {
        self.as_fake()
            .expect("GoogleAdsConversions is not faked")
            .assert_recorded(event_name, value);
    }

    /// Assert a recorded conversion matches `predicate` on a faked tracker.
    #[track_caller]
    pub fn assert_recorded_where(&self, predicate: impl Fn(&FakeRecordedConversion) -> bool) {
        self.as_fake()
            .expect("GoogleAdsConversions is not faked")
            .assert_recorded_where(predicate);
    }

    /// Assert a conversion was not recorded on a faked tracker.
    #[track_caller]
    pub fn assert_not_recorded(&self, event_name: &str) {
        self.as_fake()
            .expect("GoogleAdsConversions is not faked")
            .assert_not_recorded(event_name);
    }

    /// Assert nothing was recorded on a faked tracker.
    #[track_caller]
    pub fn assert_nothing_recorded(&self) {
        self.as_fake()
            .expect("GoogleAdsConversions is not faked")
            .assert_nothing_recorded();
    }

    /// Assert exact count of recorded conversions on a faked tracker.
    #[track_caller]
    pub fn assert_recorded_count(&self, count: usize) {
        self.as_fake()
            .expect("GoogleAdsConversions is not faked")
            .assert_recorded_count(count);
    }
}

fn dirty_bucket_key(click_id: &str) -> String {
    let hash = crc32fast::hash(click_id.as_bytes());
    format!(
        "{}{}",
        GoogleAdsConversions::DIRTY_BUCKET_PREFIX,
        hash % GoogleAdsConversions::DIRTY_BUCKETS
    )
}

fn identifier_type_for(
    click_id: &str,
    lead_data: Option<&TrackingData>,
    cached: &[ConversionRecord],
) -> &'static str {
    if let Some(data) = lead_data {
        if data.gbraid.as_deref() == Some(click_id) {
            return ClickIdentifier::GBRAID;
        }
        if data.wbraid.as_deref() == Some(click_id) {
            return ClickIdentifier::WBRAID;
        }
        if data.gclid.as_deref() == Some(click_id) {
            return ClickIdentifier::GCLID;
        }
    }

    for conv in cached {
        if conv.gbraid.as_deref() == Some(click_id) {
            return ClickIdentifier::GBRAID;
        }
        if conv.wbraid.as_deref() == Some(click_id) {
            return ClickIdentifier::WBRAID;
        }
        if conv.gclid.as_deref() == Some(click_id) {
            return ClickIdentifier::GCLID;
        }
    }

    if ClickIdentifier::looks_like_braid(click_id) {
        ClickIdentifier::GBRAID
    } else {
        ClickIdentifier::GCLID
    }
}

fn session_or_cookie(request: &Request, session_key: &str, cookie_key: &str) -> Option<String> {
    if let Ok(session) = request.session()
        && let Some(val) = session.get::<String>(session_key)
        && !val.is_empty()
    {
        return Some(val);
    }

    if let Some(val) = request.cookie(cookie_key)
        && !val.is_empty()
    {
        return Some(val);
    }

    None
}

fn non_empty_opt(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}
