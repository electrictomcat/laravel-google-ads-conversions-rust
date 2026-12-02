use laravel::console::{Console, command};
use laravel::container::Inject;

use crate::tracker::GoogleAdsConversions;
use crate::uploader::ConversionUploader;

/// Flush cached conversions to the database and upload pending conversions to Google Ads.
#[command("ad-conversions:upload", visible_alias = "google-ads:upload")]
pub async fn upload_command(
    /// Validate conversion uploads with Google Ads without committing them.
    #[arg(long)]
    dry_run: bool,
    /// Force upload pending conversions immediately, ignoring the delay window.
    #[arg(long)]
    force: bool,
    /// Override the upload delay window in hours.
    #[arg(long)]
    delay: Option<u64>,
    console: &mut Console,
    tracker: Inject<GoogleAdsConversions>,
    uploader: Inject<ConversionUploader>,
) -> laravel::Result<()> {
    console.info("Flushing cache buffer to database...");
    tracker.sync_to_database().await?;

    let delay_hours = if force { Some(0) } else { delay };

    if dry_run {
        console.warn(
            "Running in DRY-RUN mode (validate_only = true). No actual conversions will be recorded.",
        );
    }

    console.info("Uploading eligible pending conversions to Google Ads API...");
    let count = uploader
        .upload_pending_conversions(delay_hours, Some(dry_run))
        .await?;

    console.info(format!("Completed! Processed {count} conversion(s)."));
    Ok(())
}
