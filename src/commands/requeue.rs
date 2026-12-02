use std::str::FromStr;
use std::sync::Arc;

use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::time::{Timestamp, civil};

use crate::contracts::{HasConversions, LeadStore};
use crate::dto::ConversionStatus;
use crate::uploader::ConversionUploader;

/// Reset failed, rejected, or falsely uploaded conversions back to pending so they can be re-uploaded.
#[command("ad-conversions:requeue", visible_alias = "google-ads:requeue")]
pub async fn requeue_command(
    /// Statuses to reset back to pending (defaults to failed,rejected).
    #[arg(long = "status")]
    statuses: Vec<String>,
    /// Only reset conversions recorded or updated on/after this date/time.
    #[arg(long)]
    since: Option<String>,
    /// Only reset conversions recorded or updated on/before this date/time.
    #[arg(long)]
    until: Option<String>,
    /// Only reset conversions matching specific event name(s).
    #[arg(long = "event")]
    events: Vec<String>,
    /// Only reset conversions on specific lead ID(s).
    #[arg(long = "lead")]
    lead_ids: Vec<i64>,
    /// Immediately upload pending conversions after resetting.
    #[arg(long)]
    upload: bool,
    /// Preview how many conversions would be reset without saving changes.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
    store: Inject<Arc<dyn LeadStore>>,
    uploader: Inject<ConversionUploader>,
) -> laravel::Result<()> {
    let target_statuses: Vec<ConversionStatus> = if statuses.is_empty() {
        vec![ConversionStatus::Failed, ConversionStatus::Rejected]
    } else {
        statuses
            .iter()
            .flat_map(|s| s.split(','))
            .filter_map(|s| match s.trim().to_ascii_lowercase().as_str() {
                "pending" => Some(ConversionStatus::Pending),
                "uploaded" => Some(ConversionStatus::Uploaded),
                "failed" => Some(ConversionStatus::Failed),
                "rejected" => Some(ConversionStatus::Rejected),
                _ => None,
            })
            .collect()
    };

    let event_filters: Vec<String> = events
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();

    let since_ts = since.as_deref().and_then(parse_datetime_to_epoch);
    let until_ts = until.as_deref().and_then(parse_datetime_to_epoch);

    let mut leads = if lead_ids.is_empty() {
        store.find_with_conversions().await?
    } else {
        store.find_by_ids_with_conversions(&lead_ids).await?
    };

    let mut requeued_conversions = 0_usize;
    let mut affected_leads = 0_usize;

    for lead in &mut leads {
        let mut conversions = lead.get_conversions().to_vec();
        let mut modified = false;

        for conv in &mut conversions {
            if !target_statuses.contains(&conv.status) {
                continue;
            }

            if !event_filters.is_empty() && !event_filters.iter().any(|e| e == &conv.event) {
                continue;
            }

            let recorded_at = conv.timestamp;
            let status_at = conv
                .uploaded_at
                .or(conv.failed_at)
                .or(conv.rejected_at)
                .unwrap_or(recorded_at);

            if let Some(since_epoch) = since_ts
                && recorded_at.max(status_at) < since_epoch
            {
                continue;
            }

            if let Some(until_epoch) = until_ts {
                let lower = if recorded_at != 0 {
                    recorded_at.min(if status_at != 0 {
                        status_at
                    } else {
                        recorded_at
                    })
                } else {
                    status_at
                };
                if lower > until_epoch {
                    continue;
                }
            }

            conv.status = ConversionStatus::Pending;
            conv.uploaded_at = None;
            conv.failed_at = None;
            conv.rejected_at = None;
            conv.error = None;
            conv.retry_count = None;

            modified = true;
            requeued_conversions += 1;
        }

        if modified {
            affected_leads += 1;
            if !dry_run {
                lead.set_conversions(conversions);
                store.save(lead).await?;
            }
        }
    }

    if dry_run {
        console.info(format!(
            "Dry run: {requeued_conversions} conversion(s) across {affected_leads} lead(s) would be reset to pending."
        ));
        return Ok(());
    }

    console.info(format!(
        "Reset {requeued_conversions} conversion(s) across {affected_leads} lead(s) back to pending."
    ));

    if upload && requeued_conversions > 0 {
        console.info("Uploading pending conversions...");
        let uploaded = uploader
            .upload_pending_conversions(Some(0), Some(false))
            .await?;
        console.info(format!("Completed! Uploaded {uploaded} conversion(s)."));
    }

    Ok(())
}

fn parse_datetime_to_epoch(input: &str) -> Option<i64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(epoch) = trimmed.parse::<i64>() {
        return Some(epoch);
    }

    if let Ok(ts) = Timestamp::from_str(trimmed) {
        return Some(ts.as_second());
    }

    if let Ok(dt) = civil::DateTime::from_str(trimmed)
        && let Ok(zdt) = dt.in_tz("UTC")
    {
        return Some(Timestamp::from(zdt).as_second());
    }

    if let Ok(d) = civil::Date::from_str(trimmed)
        && let Ok(zdt) = d.at(0, 0, 0, 0).in_tz("UTC")
    {
        return Some(Timestamp::from(zdt).as_second());
    }

    None
}
