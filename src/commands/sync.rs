use laravel::console::{Console, command};
use laravel::container::Inject;

use crate::tracker::GoogleAdsConversions;

/// Flush cached conversions and visitor tracking data into the database.
#[command("ad-conversions:sync", visible_alias = "google-ads:sync")]
pub async fn sync_command(
    console: &mut Console,
    tracker: Inject<GoogleAdsConversions>,
) -> laravel::Result<()> {
    console.info("Flushing cache buffer to database...");
    tracker.sync_to_database().await?;
    console.info("Sync complete.");
    Ok(())
}
