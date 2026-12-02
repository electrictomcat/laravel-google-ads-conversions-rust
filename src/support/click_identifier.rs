use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The kind of Google click identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickIdentifierKind {
    Gclid,
    Gbraid,
    Wbraid,
}

impl ClickIdentifierKind {
    /// Returns the lowercase wire/column name (`"gclid"`, `"gbraid"`, or `"wbraid"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gclid => "gclid",
            Self::Gbraid => "gbraid",
            Self::Wbraid => "wbraid",
        }
    }
}

impl fmt::Display for ClickIdentifierKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A click identifier that knows which kind it is.
///
/// Google keeps `gclid`, `gbraid`, and `wbraid` in three separate fields and rejects
/// a value placed in the wrong one. Carrying the [`ClickIdentifierKind`] alongside
/// the value ensures it is routed to the right field.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ClickIdentifier {
    pub kind: ClickIdentifierKind,
    pub value: String,
}

impl ClickIdentifier {
    pub const GCLID: &'static str = "gclid";
    pub const GBRAID: &'static str = "gbraid";
    pub const WBRAID: &'static str = "wbraid";
    const BRAID_PREFIX: &'static str = "0AAAAA";

    /// Construct a GCLID identifier.
    #[must_use]
    pub fn gclid(value: impl Into<String>) -> Self {
        Self {
            kind: ClickIdentifierKind::Gclid,
            value: value.into(),
        }
    }

    /// Construct a GBRAID identifier.
    #[must_use]
    pub fn gbraid(value: impl Into<String>) -> Self {
        Self {
            kind: ClickIdentifierKind::Gbraid,
            value: value.into(),
        }
    }

    /// Construct a WBRAID identifier.
    #[must_use]
    pub fn wbraid(value: impl Into<String>) -> Self {
        Self {
            kind: ClickIdentifierKind::Wbraid,
            value: value.into(),
        }
    }

    /// Construct from a type string (`"gclid"`, `"gbraid"`, `"wbraid"`) and value.
    /// Unknown types default to `Gclid`, matching the PHP `ClickIdentifier::make`.
    #[must_use]
    pub fn make(kind: &str, value: impl Into<String>) -> Self {
        let parsed = match kind {
            Self::GBRAID => ClickIdentifierKind::Gbraid,
            Self::WBRAID => ClickIdentifierKind::Wbraid,
            _ => ClickIdentifierKind::Gclid,
        };
        Self {
            kind: parsed,
            value: value.into(),
        }
    }

    /// Whether a value looks like a `gbraid` or `wbraid` (`0AAAAA...`) rather than a `gclid`.
    #[must_use]
    pub fn looks_like_braid(value: &str) -> bool {
        value.starts_with(Self::BRAID_PREFIX)
    }

    /// Whether this identifier is a `gclid`.
    #[must_use]
    pub const fn is_gclid(&self) -> bool {
        matches!(self.kind, ClickIdentifierKind::Gclid)
    }

    /// Unpack into `(gclid, gbraid, wbraid)` tuple matching `record` arguments.
    #[must_use]
    pub fn to_arguments(&self) -> (Option<String>, Option<String>, Option<String>) {
        match self.kind {
            ClickIdentifierKind::Gclid => (Some(self.value.clone()), None, None),
            ClickIdentifierKind::Gbraid => (None, Some(self.value.clone()), None),
            ClickIdentifierKind::Wbraid => (None, None, Some(self.value.clone())),
        }
    }

    /// Rebuild from something previously persisted as `"type:value"`.
    #[must_use]
    pub fn from_stored(stored: &str) -> Option<Self> {
        let (kind, value) = stored.split_once(':')?;
        if value.is_empty() {
            return None;
        }
        Some(Self::make(kind, value))
    }
}

impl fmt::Display for ClickIdentifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind, self.value)
    }
}

impl FromStr for ClickIdentifier {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_stored(s).ok_or(())
    }
}
