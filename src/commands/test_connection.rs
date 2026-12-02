use laravel::config::Section;
use laravel::console::{Console, command};
use laravel::container::Inject;

use crate::config::GoogleAdsConversionsConfig;
use crate::uploader::ConversionUploader;

/// Verify Google Ads API credentials and conversion actions.
#[command("google-ads:test-connection", visible_alias = "ad-conversions:test")]
pub async fn test_connection_command(
    /// Skip resolving configured conversion action names.
    #[arg(long)]
    skip_actions: bool,
    console: &mut Console,
    config: Section<GoogleAdsConversionsConfig>,
    uploader: Inject<ConversionUploader>,
) -> laravel::Result<u8> {
    if config.customer_id.trim().is_empty() {
        console.error(
            "Google Ads Customer ID is not set. Run `laravel google-ads:install` or set GOOGLE_ADS_CUSTOMER_ID in your .env",
        );
        return Ok(1);
    }

    console.info(format!(
        "Testing Google Ads API connection for Customer ID: {}",
        config.customer_id
    ));

    let result = uploader.probe_account().await;
    if !result.success {
        console.error(format!("Connection failed: {}", result.message));
        return Ok(1);
    }

    let account_desc = result
        .descriptive_name
        .as_deref()
        .unwrap_or("Google Ads Account");
    console.info(format!(
        "Google Ads connection verified successfully for: {account_desc}"
    ));

    if !skip_actions && !config.events.is_empty() {
        console.line("Validating conversion action names against Google Ads account:");
        for event_cfg in config.events.values() {
            let name = event_cfg.action();
            if let Some(resource_name) = uploader.resolve_action_resource_name(name).await {
                console.success(format!("{name} -> {resource_name}"));
            } else {
                console.error(format!("{name}: Conversion action not found"));
            }
        }
    }

    Ok(0)
}
