use thiserror::Error;

/// Errors returned by the Google Ads offline conversions package.
#[derive(Debug, Error)]
pub enum GoogleAdsError {
    /// Missing required OAuth or Google Ads API credentials.
    #[error("{0}")]
    MissingCredentials(String),

    /// Failed to obtain or refresh an OAuth 2.0 access token.
    #[error("{0}")]
    OAuthError(String),

    /// An HTTP or API error communicating with Google endpoints.
    #[error("{0}")]
    ApiError(String),

    /// An underlying Laravel framework error.
    #[error("{0}")]
    Framework(String),

    /// A serialization or deserialization error.
    #[error(transparent)]
    Serialization(#[from] serde_json::Error),

    /// An I/O error (for example, writing `.env` or binding the OAuth listener).
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<laravel::Error> for GoogleAdsError {
    fn from(err: laravel::Error) -> Self {
        Self::Framework(err.to_string())
    }
}

/// Package result alias.
pub type Result<T, E = GoogleAdsError> = std::result::Result<T, E>;
