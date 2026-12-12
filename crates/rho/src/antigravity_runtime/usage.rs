//! Antigravity quota for `/limits`, read from `agy usage --json`.
//!
//! agy 1.5.22 added `agy usage`. Its JSON names model groups that share a
//! 5-hour and a weekly bucket, each with the fraction left and a reset time.
//! The whole call took 1.2 s (agy 1.5.22, three runs) and printed 2 KB.

use std::time::Duration;

use serde::Deserialize;

use crate::{
    cli_runtime::CliExecutable,
    usage_limits::{probe, ProviderUsageLimits, UsageLimitWindow, UsageLimitsError},
};

/// `/limits` section label.
pub(crate) const PROVIDER: &str = "Antigravity";

/// Spawn to exit: 1.2 s measured, so only a hung agy reaches this.
const USAGE_BUDGET: Duration = Duration::from_secs(10);

const USAGE_ARGS: &[&str] = &["usage", "--json"];

/// Sign-in belongs to agy; discovery never launches it.
pub(crate) fn installed() -> Option<CliExecutable> {
    probe::installed(super::executable::AGY_PROGRAM)
}

/// The section's windows, or `None` without an installed agy.
pub(crate) async fn fetch_limits() -> Result<Option<ProviderUsageLimits>, UsageLimitsError> {
    let Some(agy) = installed() else {
        return Ok(None);
    };
    Ok(Some(ProviderUsageLimits {
        provider: PROVIDER.into(),
        windows: fetch(&agy).await?,
    }))
}

/// Runs `agy usage --json` and returns its buckets as `/limits` rows.
async fn fetch(agy: &CliExecutable) -> Result<Vec<UsageLimitWindow>, UsageLimitsError> {
    let failed = || UsageLimitsError::Command {
        provider: PROVIDER,
        detail: "could not read agy usage".into(),
    };
    let output = probe::run(agy, USAGE_ARGS, USAGE_BUDGET)
        .await
        .filter(|output| output.status.success())
        .ok_or_else(failed)?;
    parse(&output.stdout).map_err(|()| failed())
}

/// `agy usage --json` stdout → rows: each group's 5-hour bucket, then its
/// weekly one, in agy's group order.
fn parse(stdout: &[u8]) -> Result<Vec<UsageLimitWindow>, ()> {
    let report: UsageReport = serde_json::from_slice(stdout).map_err(|_| ())?;
    if report.status != "SUCCESS" {
        return Err(());
    }
    let mut windows = Vec::new();
    for (index, group) in report.command.data.groups.into_iter().enumerate() {
        let label = match group.name.trim() {
            "Gemini" | "Gemini Models" | "Gemini models" => "Gemini".to_owned(),
            "Claude and GPT" | "Claude and GPT models" | "Claude and GPT Models" => {
                "Claude and GPT".to_owned()
            }
            _ => format!("Group {}", index + 1),
        };
        let mut buckets = group.buckets;
        buckets.sort_by_key(|bucket| bucket.window);
        for (index, bucket) in buckets.into_iter().enumerate() {
            let label = match bucket.window {
                BucketWindow::FiveHour => format!("{label} 5-hour"),
                BucketWindow::Weekly => format!("{label} Weekly"),
                BucketWindow::Other => format!("{label} Window {}", index + 1),
            };
            windows.push(UsageLimitWindow {
                label,
                remaining_percent: Some((bucket.remaining_fraction * 100.0).clamp(0.0, 100.0)),
                resets_at_unix: reset_unix(&bucket.reset_time),
                note: None,
            });
        }
    }
    Ok(windows)
}

/// Declaration order is row order. Never display arbitrary CLI text.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
enum BucketWindow {
    #[serde(rename = "5h")]
    FiveHour,
    #[serde(rename = "weekly")]
    Weekly,
    #[serde(other)]
    Other,
}

/// agy stamps a bucket nothing has drawn from with the Unix epoch.
fn reset_unix(reset_time: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(reset_time)
        .ok()
        .map(|reset| reset.timestamp())
        .filter(|&unix| unix > 0)
}

#[derive(Deserialize)]
struct UsageReport {
    status: String,
    command: UsageCommand,
}

#[derive(Deserialize)]
struct UsageCommand {
    data: UsageData,
}

#[derive(Deserialize)]
struct UsageData {
    groups: Vec<UsageGroup>,
}

#[derive(Deserialize)]
struct UsageGroup {
    name: String,
    buckets: Vec<UsageBucket>,
}

#[derive(Deserialize)]
struct UsageBucket {
    window: BucketWindow,
    remaining_fraction: f64,
    reset_time: String,
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
