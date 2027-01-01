//! Antigravity quota for `/limits`, read from `agy usage --json`.
//!
//! agy 1.5.22 added `agy usage`. Its JSON names model groups that share a
//! 5-hour and a weekly bucket, each with the fraction left and a reset time.
//! The whole call took 1.2 s (agy 1.5.22, three runs) and printed 2 KB.

use std::time::Duration;

use serde::Deserialize;

use crate::usage_limits::{probe, ProviderUsageLimits, UsageLimitWindow};
use rho_other_agents::cli_runtime::CliExecutable;
use rho_protocol::LimitsFailure;

/// `/limits` section label.
pub(crate) const PROVIDER: &str = "Antigravity";

/// Spawn to exit: 1.2 s measured, so only a hung agy reaches this.
const USAGE_BUDGET: Duration = Duration::from_secs(10);

const USAGE_ARGS: &[&str] = &["usage", "--json"];

/// Sign-in belongs to agy; discovery never launches it.
pub(crate) fn installed() -> Option<CliExecutable> {
    probe::installed(rho_other_agents::antigravity_runtime::executable::AGY_PROGRAM)
}

pub(crate) async fn fetch_limits(
    agy: &CliExecutable,
) -> Result<ProviderUsageLimits, LimitsFailure> {
    Ok(ProviderUsageLimits {
        windows: fetch(agy).await?,
        partial: false,
    })
}

/// Runs `agy usage --json` and returns its buckets as `/limits` rows.
async fn fetch(agy: &CliExecutable) -> Result<Vec<UsageLimitWindow>, LimitsFailure> {
    let output = probe::run(agy, USAGE_ARGS, USAGE_BUDGET)
        .await
        .ok_or(LimitsFailure::Unavailable)?;
    if !output.status.success() {
        if rho_other_agents::antigravity_runtime::auth::asks_for_sign_in(&output) {
            return Err(LimitsFailure::SignedOut);
        }
        return Err(LimitsFailure::Unavailable);
    }
    parse(&output.stdout).map_err(|()| LimitsFailure::Unavailable)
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
                resets_at_unix: reset_unix(bucket.reset_time.as_deref()),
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

/// A bucket nothing has drawn from has no reset: agy 1.6.7 leaves the time
/// out, 1.5.22 stamps the Unix epoch.
fn reset_unix(reset_time: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(reset_time?)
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
    reset_time: Option<String>,
}

#[cfg(test)]
#[path = "antigravity_tests.rs"]
mod tests;
