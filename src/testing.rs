use std::sync::{Arc, Mutex};

use crate::dto::ConversionPayload;
use crate::support::{ClickIdentifier, ConsentInput, UserDataInput};

/// A recorded conversion captured by [`GoogleAdsConversionsFake`].
#[derive(Debug, Clone, PartialEq)]
pub struct FakeRecordedConversion {
    pub event: String,
    pub value: Option<f64>,
    pub currency: Option<String>,
    pub gclid: Option<String>,
    pub gbraid: Option<String>,
    pub wbraid: Option<String>,
    pub order_id: Option<String>,
    pub conversion_date_time: Option<i64>,
    pub consent: Option<ConsentInput>,
    pub user_identifiers: UserDataInput,
}

#[derive(Debug, Clone)]
struct FakeState {
    fake_gclid: Option<String>,
    fake_gbraid: Option<String>,
    fake_wbraid: Option<String>,
    recorded: Vec<FakeRecordedConversion>,
}

/// In-memory test double for `GoogleAdsConversions`.
///
/// Install it into a test application with `app.swap(GoogleAdsConversions::fake())`
/// (or construct directly via `GoogleAdsConversionsFake::new(...)`).
#[derive(Debug, Clone)]
pub struct GoogleAdsConversionsFake {
    state: Arc<Mutex<FakeState>>,
}

impl Default for GoogleAdsConversionsFake {
    fn default() -> Self {
        Self::new(Some("fake-gclid-12345".to_owned()), None, None)
    }
}

impl GoogleAdsConversionsFake {
    /// Create a new fake with explicit initial click identifiers.
    #[must_use]
    pub fn new(
        fake_gclid: Option<String>,
        fake_gbraid: Option<String>,
        fake_wbraid: Option<String>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                fake_gclid,
                fake_gbraid,
                fake_wbraid,
                recorded: Vec::new(),
            })),
        }
    }

    /// Record a conversion into the fake's in-memory log.
    #[allow(clippy::too_many_arguments)]
    pub fn record_raw(
        &self,
        event_name: impl Into<String>,
        value: Option<f64>,
        currency: Option<String>,
        gclid: Option<String>,
        gbraid: Option<String>,
        wbraid: Option<String>,
        order_id: Option<String>,
        conversion_date_time: Option<i64>,
        consent: Option<ConsentInput>,
        user_identifiers: UserDataInput,
    ) {
        let mut guard = self.state.lock().expect("fake state mutex poisoned");
        let resolved_gclid = gclid.or_else(|| guard.fake_gclid.clone());
        let resolved_gbraid = gbraid.or_else(|| guard.fake_gbraid.clone());
        let resolved_wbraid = wbraid.or_else(|| guard.fake_wbraid.clone());

        guard.recorded.push(FakeRecordedConversion {
            event: event_name.into(),
            value,
            currency,
            gclid: resolved_gclid,
            gbraid: resolved_gbraid,
            wbraid: resolved_wbraid,
            order_id,
            conversion_date_time,
            consent,
            user_identifiers,
        });
    }

    /// Return the configured fake `gclid`.
    #[must_use]
    pub fn gclid(&self) -> Option<String> {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .fake_gclid
            .clone()
    }

    /// Set the fake `gclid`.
    pub fn set_fake_gclid(&self, gclid: Option<impl Into<String>>) -> &Self {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .fake_gclid = gclid.map(Into::into);
        self
    }

    /// Return the configured fake `gbraid`.
    #[must_use]
    pub fn gbraid(&self) -> Option<String> {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .fake_gbraid
            .clone()
    }

    /// Set the fake `gbraid`.
    pub fn set_fake_gbraid(&self, gbraid: Option<impl Into<String>>) -> &Self {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .fake_gbraid = gbraid.map(Into::into);
        self
    }

    /// Return the configured fake `wbraid`.
    #[must_use]
    pub fn wbraid(&self) -> Option<String> {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .fake_wbraid
            .clone()
    }

    /// Set the fake `wbraid`.
    pub fn set_fake_wbraid(&self, wbraid: Option<impl Into<String>>) -> &Self {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .fake_wbraid = wbraid.map(Into::into);
        self
    }

    /// Return any active click identifier string.
    #[must_use]
    pub fn click_id(&self) -> Option<String> {
        self.gclid()
            .or_else(|| self.gbraid())
            .or_else(|| self.wbraid())
    }

    /// Return any active typed [`ClickIdentifier`].
    #[must_use]
    pub fn click_identifier(&self) -> Option<ClickIdentifier> {
        if let Some(v) = self.gclid() {
            return Some(ClickIdentifier::gclid(v));
        }
        if let Some(v) = self.gbraid() {
            return Some(ClickIdentifier::gbraid(v));
        }
        if let Some(v) = self.wbraid() {
            return Some(ClickIdentifier::wbraid(v));
        }
        None
    }

    /// Whether the fake currently has any click attribution.
    #[must_use]
    pub fn has_attribution(&self) -> bool {
        self.click_identifier().is_some()
    }

    /// Clear all fake click identifiers.
    pub fn forget_gclid(&self) {
        let mut guard = self.state.lock().expect("fake state mutex poisoned");
        guard.fake_gclid = None;
        guard.fake_gbraid = None;
        guard.fake_wbraid = None;
    }

    /// Return a snapshot of all recorded conversions.
    #[must_use]
    pub fn recorded(&self) -> Vec<FakeRecordedConversion> {
        self.state
            .lock()
            .expect("fake state mutex poisoned")
            .recorded
            .clone()
    }

    /// Assert that a conversion matching `event_name` (and optional `value`) was recorded.
    #[track_caller]
    pub fn assert_recorded(&self, event_name: &str, value: Option<f64>) {
        let recorded = self.recorded();
        let matched = recorded.iter().any(|entry| {
            if entry.event != event_name {
                return false;
            }
            if let Some(expected_val) = value {
                let actual = entry.value.unwrap_or(0.0);
                if (actual - expected_val).abs() > f64::EPSILON {
                    return false;
                }
            }
            true
        });

        assert!(
            matched,
            "Failed asserting that Google Ads conversion '{event_name}' was recorded. Recorded: {recorded:#?}"
        );
    }

    /// Assert that at least one recorded conversion matches `predicate`.
    #[track_caller]
    pub fn assert_recorded_where(&self, predicate: impl Fn(&FakeRecordedConversion) -> bool) {
        let recorded = self.recorded();
        assert!(
            recorded.iter().any(predicate),
            "Failed asserting that a matching Google Ads conversion was recorded. Recorded: {recorded:#?}"
        );
    }

    /// Assert that no conversion with `event_name` was recorded.
    #[track_caller]
    pub fn assert_not_recorded(&self, event_name: &str) {
        let recorded = self.recorded();
        let count = recorded.iter().filter(|e| e.event == event_name).count();
        assert_eq!(
            count, 0,
            "Failed asserting that Google Ads conversion '{event_name}' was not recorded."
        );
    }

    /// Assert that no recorded conversion matches `predicate`.
    #[track_caller]
    pub fn assert_not_recorded_where(&self, predicate: impl Fn(&FakeRecordedConversion) -> bool) {
        let recorded = self.recorded();
        let count = recorded.iter().filter(|e| predicate(e)).count();
        assert_eq!(
            count, 0,
            "Failed asserting that no matching Google Ads conversion was recorded."
        );
    }

    /// Assert that zero conversions were recorded.
    #[track_caller]
    pub fn assert_nothing_recorded(&self) {
        let recorded = self.recorded();
        assert!(
            recorded.is_empty(),
            "Failed asserting that no Google Ads conversions were recorded. Recorded: {recorded:#?}"
        );
    }

    /// Assert the exact number of recorded conversions.
    #[track_caller]
    pub fn assert_recorded_count(&self, expected: usize) {
        let recorded = self.recorded();
        assert_eq!(
            recorded.len(),
            expected,
            "Failed asserting that exactly {expected} Google Ads conversions were recorded (got {}).",
            recorded.len()
        );
    }
}

impl From<&FakeRecordedConversion> for ConversionPayload {
    fn from(entry: &FakeRecordedConversion) -> Self {
        let mut payload = Self::new(entry.event.clone());
        payload.value = entry.value;
        payload.currency = entry.currency.clone();
        payload.order_id = entry.order_id.clone();
        if let Some(ts) = entry.conversion_date_time {
            payload.timestamp = ts;
        }
        payload.gclid = entry.gclid.clone();
        payload.gbraid = entry.gbraid.clone();
        payload.wbraid = entry.wbraid.clone();
        payload.consent = entry.consent.clone();
        payload.user_data.email = entry.user_identifiers.email.clone();
        payload.user_data.phone = entry.user_identifiers.phone.clone();
        payload.user_data.phone_number = entry.user_identifiers.phone_number.clone();
        payload
    }
}
