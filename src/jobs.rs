use laravel::cache;
use laravel::container::Inject;
use laravel::queue::{Queueable, job};
use laravel::time::ToSpan;

use crate::tracker::GoogleAdsConversions;
use crate::uploader::ConversionUploader;

/// Two-step pipeline runner: flushes cached conversions to the database and uploads
/// eligible pending/failed conversions to Google.
///
/// Uses an 1800-second cache lock to guarantee uniqueness across concurrent workers.
#[derive(Debug, Clone, Default, Queueable)]
pub struct UploadPendingConversions;

#[job]
impl UploadPendingConversions {
    /// Uniqueness lock duration in seconds (30 minutes).
    pub const UNIQUE_FOR_SECONDS: i64 = 1800;
    const LOCK_KEY: &'static str = "google_ads_upload_pending_conversions_lock";

    pub async fn handle(
        self,
        tracker: Inject<GoogleAdsConversions>,
        uploader: Inject<ConversionUploader>,
    ) -> laravel::Result<()> {
        if let Ok(lock) = cache::lock(Self::LOCK_KEY, Self::UNIQUE_FOR_SECONDS.seconds()) {
            if !lock.acquire().await? {
                tracing::info!(
                    "[GoogleAdsConversions] UploadPendingConversions already running; skipping duplicate run."
                );
                return Ok(());
            }

            let res = async {
                tracker.sync_to_database().await?;
                uploader.upload_pending_conversions(None, None).await?;
                Ok::<(), laravel::Error>(())
            }
            .await;

            let _ = lock.release().await;
            return res;
        }

        tracker.sync_to_database().await?;
        uploader.upload_pending_conversions(None, None).await?;
        Ok(())
    }
}
