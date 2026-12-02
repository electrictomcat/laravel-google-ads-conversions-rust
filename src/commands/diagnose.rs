use std::collections::HashMap;
use std::sync::Arc;

use laravel::config::Section;
use laravel::console::{Console, command};
use laravel::container::Inject;
use laravel::time::{Dates, Timestamp, ToSpan};

use crate::config::GoogleAdsConversionsConfig;
use crate::contracts::{HasConversions, LeadStore};
use crate::dto::ConversionStatus;
use crate::tracker::GoogleAdsConversions;
use crate::uploader::ConversionUploader;

const CLICK_RETENTION_DAYS: i64 = 90;

/// Diagnose attribution problems: what Google reports, and what our own data looks like.
#[command("ad-conversions:diagnose")]
pub async fn diagnose_command(
    /// How far back to look at local conversions (in days).
    #[arg(long, default_value_t = 30)]
    days: u64,
    console: &mut Console,
    config: Section<GoogleAdsConversionsConfig>,
    tracker: Inject<GoogleAdsConversions>,
    uploader: Inject<ConversionUploader>,
    store: Inject<Arc<dyn LeadStore>>,
) -> laravel::Result<u8> {
    console.info("Google Ads offline conversion attribution diagnostics");

    let mut problems = 0_usize;
    problems += report_google_diagnostics(console, &uploader).await;
    problems += report_local_data(console, &tracker, store.as_ref(), days).await?;
    problems += report_configuration(console, &config);

    console.new_line();

    if problems > 0 {
        console.warn(format!("{problems} thing(s) worth looking at above."));
        Ok(1)
    } else {
        console.info("Nothing obviously wrong.");
        Ok(0)
    }
}

async fn report_google_diagnostics(console: &mut Console, uploader: &ConversionUploader) -> usize {
    console.new_line();
    console.info("What Google reports about our uploads");

    let summary = uploader.upload_diagnostics().await;
    if !summary.ok {
        console.warn(format!(
            "Could not read Google's diagnostics: {}",
            summary.message
        ));
        console.line("  Fix the credentials first — run `laravel google-ads:test-connection`.");
        return 1;
    }

    if summary.rows.is_empty() {
        console.line("  Google has no offline-conversion diagnostics for this account yet.");
        console.line("  That is normal if nothing has been uploaded in the last 90 days.");
        return 0;
    }

    let mut problems = 0_usize;
    for row in summary.rows {
        let total = row.successful_count + row.failed_count;
        let last_part = row
            .last_upload
            .as_deref()
            .map(|ts| format!("  •  last upload {ts}"))
            .unwrap_or_default();

        console.line(format!(
            "  Status {}  •  {} of {} accepted{}",
            row.status, row.successful_count, total, last_part
        ));

        if row.status != "EXCELLENT" || row.failed_count > 0 {
            problems += 1;
        }

        for alert in row.alerts {
            console.error(format!(
                "{} — {:.1}% of uploads",
                alert.error,
                alert.rate * 100.0
            ));
            console.line(format!("      {}", explain(&alert.error)));
        }
    }

    problems
}

async fn report_local_data(
    console: &mut Console,
    tracker: &GoogleAdsConversions,
    store: &dyn LeadStore,
    days: u64,
) -> laravel::Result<usize> {
    console.new_line();
    console.info("Our own data");

    let lookback_days = i64::try_from(days.max(1)).unwrap_or(30);
    let now_ts = Timestamp::from(laravel::now());
    let since_epoch = Timestamp::from(laravel::now().minus(lookback_days.days())).as_second();

    let stats = store.diagnostic_stats_since(since_epoch).await?;
    if stats.total_leads == 0 {
        console.line(format!(
            "  No leads recorded in the last {lookback_days} days."
        ));
        return Ok(0);
    }

    let mut problems = 0_usize;

    let has_gclid = tracker.model_has_column("gclid").await?;
    let has_gbraid = tracker.model_has_column("gbraid").await?;
    let has_wbraid = tracker.model_has_column("wbraid").await?;

    if !has_gbraid || !has_wbraid {
        console.warn("Table is missing gbraid/wbraid columns.");
        console.line(
            "    Run `laravel migrate` with the latest package migrations to enable iOS ATT click attribution.",
        );
        problems += 1;
    }

    if has_gclid && !tracker.model_column_is_nullable("gclid").await? {
        console.warn("Table column 'gclid' is NOT NULL.");
        console
            .line("    Incoming GBRAID/WBRAID leads without a GCLID will fail database insertion.");
        problems += 1;
    }

    let attributable = stats.total_leads.saturating_sub(stats.unattributable_leads);
    let rate = (attributable as f64 / stats.total_leads as f64) * 100.0;
    console.line(format!(
        "  Leads with a click identifier: {rate:.1}% ({} leads)",
        stats.total_leads
    ));

    if stats.unattributable_leads > 0 {
        console.line(format!(
            "    {} have none, so nothing can be uploaded for them.",
            stats.unattributable_leads
        ));
        console.line(
            "    Usually auto-tagging off in Google Ads, or a redirect dropping the query string.",
        );
        problems += 1;
    }

    if stats.misfiled_braids > 0 {
        console.error(format!(
            "{} lead(s) have a gbraid/wbraid stored in the gclid column.",
            stats.misfiled_braids
        ));
        console.line("    Google answers \"The imported gclid could not be decoded\" for these.");
        console.line(
            "    They are re-routed automatically on upload; store a ClickIdentifier to stop it recurring.",
        );
        problems += 1;
    }

    let leads = store.find_with_conversions().await?;
    let mut pending = 0_usize;
    let mut stale = 0_usize;
    let mut failed = 0_usize;
    let mut rejected = 0_usize;
    let mut failed_reasons: HashMap<String, usize> = HashMap::new();
    let mut rejected_reasons: HashMap<String, usize> = HashMap::new();

    for lead in leads {
        for conv in lead.get_conversions() {
            match conv.status {
                ConversionStatus::Pending => {
                    pending += 1;
                    let age_days = (now_ts.as_second() - conv.timestamp).abs() / 86_400;
                    if age_days > CLICK_RETENTION_DAYS {
                        stale += 1;
                    }
                }
                ConversionStatus::Failed => {
                    failed += 1;
                    let reason = conv.error.clone().unwrap_or_else(|| "Unknown".to_owned());
                    *failed_reasons.entry(reason).or_default() += 1;
                }
                ConversionStatus::Rejected => {
                    rejected += 1;
                    let reason = conv.error.clone().unwrap_or_else(|| "Unknown".to_owned());
                    *rejected_reasons.entry(reason).or_default() += 1;
                }
                ConversionStatus::Uploaded => {}
            }
        }
    }

    console.line(format!("  Pending conversions: {pending}"));
    if stale > 0 {
        console.error(format!(
            "{stale} are older than {CLICK_RETENTION_DAYS} days and can never be attributed."
        ));
        console.line("    Google keeps click data for 90 days. Check the upload job is running.");
        problems += 1;
    }

    if failed > 0 {
        console.warn(format!(
            "{failed} conversion(s) were rejected by Google and are awaiting retry:"
        ));
        let mut sorted: Vec<_> = failed_reasons.into_iter().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
        for (reason, count) in sorted.into_iter().take(5) {
            let truncated: String = reason.chars().take(110).collect();
            console.line(format!("    {count}x {truncated}"));
        }
        problems += 1;
    }

    if rejected > 0 {
        console.error(format!(
            "{rejected} conversion(s) permanently rejected (exhausted max retries):"
        ));
        let mut sorted: Vec<_> = rejected_reasons.into_iter().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.1));
        for (reason, count) in sorted.into_iter().take(5) {
            let truncated: String = reason.chars().take(110).collect();
            console.line(format!("    {count}x {truncated}"));
        }
        problems += 1;
    }

    Ok(problems)
}

fn report_configuration(console: &mut Console, config: &GoogleAdsConversionsConfig) -> usize {
    console.new_line();
    console.info("Configuration");

    let mut problems = 0_usize;
    console.line(format!("  Upload API: {}", config.upload_api.as_str()));

    let cookie_days = config.cookies.lifetime_minutes / 60 / 24;
    if cookie_days < u64::try_from(CLICK_RETENTION_DAYS).unwrap_or(90) {
        console.warn(format!(
            "Click identifiers are kept for {cookie_days} days, but Google accepts conversions for {CLICK_RETENTION_DAYS}."
        ));
        console.line(format!(
            "    Anything converting after {cookie_days} days has no identifier left to attribute."
        ));
        problems += 1;
    } else {
        console.line(format!("  Cookie lifetime: {cookie_days} days"));
    }

    if config.upload_delay_hours < 6 {
        console.warn(format!(
            "Upload delay is {}h; Google refuses conversions whose click is under 6 hours old.",
            config.upload_delay_hours
        ));
        problems += 1;
    } else {
        console.line(format!("  Upload delay: {}h", config.upload_delay_hours));
    }

    let consent_mode = config.privacy.cookie_consent.as_str();
    console.line(format!("  Cookie consent mode: {consent_mode}"));
    if consent_mode == "auto" {
        console
            .line("    Identifiers are only stored once a consent cookie is present. If the CMP");
        console
            .line("    is not detected, nothing is captured at all — check consent_cookie_names.");
    }

    if config.privacy.retention_days < u64::try_from(CLICK_RETENTION_DAYS).unwrap_or(90) {
        console.warn(format!(
            "Retention prunes at {} days, before Google's {CLICK_RETENTION_DAYS}-day window closes.",
            config.privacy.retention_days
        ));
        problems += 1;
    }

    problems
}

/// Plain-English cause for the errors Google reports most often.
#[must_use]
pub fn explain(error: &str) -> &'static str {
    if error.contains("Data Manager API") || error.contains("UploadClickConversions") {
        "Google blocks new integrations from UploadClickConversions. Use the Data Manager API (upload_api = data_manager) and re-authorize with the datamanager OAuth scope."
    } else if error.contains("ACCESS_TOKEN_SCOPE_INSUFFICIENT")
        || error.contains("insufficient authentication scopes")
    {
        "Your OAuth refresh token is missing the https://www.googleapis.com/auth/datamanager scope. Run `laravel google-ads:install --setup` to re-authorize."
    } else if error.contains("SERVICE_DISABLED") || error.contains("datamanager.googleapis.com") {
        "Enable the Google Data Manager API in Google Cloud Console: https://console.cloud.google.com/apis/library/datamanager.googleapis.com"
    } else if error.contains("EXPIRED") {
        "The click was older than the conversion action's click-through window when uploaded."
    } else if error.contains("TOO_RECENT_CONVERSION_ACTION") {
        "The conversion action was created less than 6 hours ago."
    } else if error.contains("TOO_RECENT") {
        "The click was under 6 hours old. Raise upload_delay_hours."
    } else if error.contains("INVALID_CUSTOMER_FOR_CLICK") {
        "The click belongs to a different Google Ads account than the one uploading."
    } else if error.contains("NO_CONVERSION_ACTION") {
        "The conversion action does not exist, is not enabled, or is not visible to this account."
    } else if error.contains("INVALID_CONVERSION_ACTION_TYPE") {
        "The conversion action is not an offline/import type."
    } else if error.contains("ORDER_ID") {
        "A conversion with this order ID was already recorded."
    } else if error.contains("DECODE") || error.contains("GCLID") {
        "A value in the gclid field is not a gclid — often a gbraid or wbraid."
    } else if error.contains("VALUE_MUST_BE_UNSET") {
        "Enhanced-conversion identifiers were sent alongside a gbraid or wbraid, which Google does not allow."
    } else {
        "See Google's ConversionUploadError reference for this code."
    }
}
