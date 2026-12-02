use laravel::mail::{Mailable, Message};
use laravel::time::Timestamp;

/// Alert email dispatched when a conversion upload fails or is permanently rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionAlertMail {
    pub alert_type: String,
    pub event_name: String,
    pub click_id: String,
    pub error_message: String,
    pub retry_count: u32,
    pub customer_id: String,
}

impl ConversionAlertMail {
    /// Construct a new conversion alert email.
    #[must_use]
    pub fn new(
        alert_type: impl Into<String>,
        event_name: impl Into<String>,
        click_id: impl Into<String>,
        error_message: impl Into<String>,
        retry_count: u32,
        customer_id: impl Into<String>,
    ) -> Self {
        Self {
            alert_type: alert_type.into(),
            event_name: event_name.into(),
            click_id: click_id.into(),
            error_message: error_message.into(),
            retry_count,
            customer_id: customer_id.into(),
        }
    }
}

impl Mailable for ConversionAlertMail {
    fn build(&self) -> laravel::Result<Message> {
        let subject = if self.alert_type == "rejected" {
            format!(
                "[Google Ads Conversions] Conversion Permanently Rejected: {}",
                self.event_name
            )
        } else {
            format!(
                "[Google Ads Conversions] Conversion Upload Failed: {}",
                self.event_name
            )
        };

        let timestamp = Timestamp::from(laravel::now()).to_string();
        let body = format!(
            "<pre>Google Ads Offline Conversion Alert\n\n\
             Type: {}\n\
             Event: {}\n\
             Customer ID: {}\n\
             Click ID: {}\n\
             Attempt: {}\n\
             Error: {}\n\
             Timestamp: {}</pre>",
            html_escape::encode_text(&self.alert_type),
            html_escape::encode_text(&self.event_name),
            html_escape::encode_text(&self.customer_id),
            html_escape::encode_text(&self.click_id),
            self.retry_count,
            html_escape::encode_text(&self.error_message),
            timestamp,
        );

        Ok(Message::new().subject(subject).html(body))
    }
}
