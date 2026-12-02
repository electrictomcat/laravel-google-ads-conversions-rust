use std::sync::Arc;

use laravel::config::Section;
use laravel::console::{Console, command};
use laravel::container::Inject;

use crate::config::GoogleAdsConversionsConfig;
use crate::contracts::LeadStore;

/// Prune expired lead records according to the configured GDPR retention window.
///
/// Leads with pending or failed conversions are preserved unless `--prune-pending`
/// (or `privacy.prune_pending = true`) is set.
#[command("ad-conversions:prune", visible_alias = "google-ads:prune")]
pub async fn prune_command(
    /// Retention window in days (defaults to `privacy.retention_days`).
    #[arg(long)]
    days: Option<u64>,
    /// Also delete leads that still have pending or failed conversions.
    #[arg(long)]
    prune_pending: bool,
    console: &mut Console,
    config: Section<GoogleAdsConversionsConfig>,
    store: Inject<Arc<dyn LeadStore>>,
) -> laravel::Result<()> {
    let retention_days = days.unwrap_or(config.privacy.retention_days);
    let effective_prune_pending = prune_pending || config.privacy.prune_pending;

    console.info(format!(
        "Pruning leads older than {retention_days} day(s)..."
    ));
    let deleted = store
        .prune_expired(retention_days, effective_prune_pending)
        .await?;
    console.info(format!("Pruned {deleted} expired lead(s)."));

    Ok(())
}
