//! The two dashboard usage reads. The proxy substitutes its own credential;
//! neither caller nor inventory can supply the request template.

use std::num::NonZeroU8;

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

#[path = "selectors.rs"]
mod selectors;

use super::{
    now_unix, receive,
    reports::{timestamp, Kind},
    retry_after, Connection, Problem, Report, DEADLINE, QUOTA_BYTES,
};

pub(super) enum Builtin {
    Claude(ClaudeTier),
    Codex { account: Option<String> },
}

pub(super) enum ClaudeTier {
    Pro,
    Max5,
    MigratedMax20,
    Unknown,
}

impl Builtin {
    pub fn claude(row: &Value) -> Self {
        let tier = match (
            row["organization_type"].as_str(),
            row["rate_limit_tier"].as_str(),
        ) {
            (Some("claude_pro"), Some("default_claude_pro")) => ClaudeTier::Pro,
            (Some("claude_max"), Some("default_claude_max_5x")) => ClaudeTier::Max5,
            (Some("claude_max"), Some("default_claude_max_20x")) => ClaudeTier::MigratedMax20,
            _ => ClaudeTier::Unknown,
        };
        Self::Claude(tier)
    }

    fn request(
        &self,
        client: &reqwest::Client,
        root: &str,
        index: &str,
    ) -> reqwest::RequestBuilder {
        // Cli-Proxy-API-Management-Center v1.29.8, src/utils/quota/constants.ts
        let (url, header) = match self {
            Self::Claude(_) => (
                "https://api.anthropic.com/api/oauth/usage",
                json!({
                    "Authorization":"Bearer $TOKEN$",
                    "Content-Type":"application/json",
                    "Accept":"application/json",
                    "anthropic-beta":"oauth-2025-04-20",
                    "User-Agent":"claude-cli/2.1.280 (external, cli)",
                }),
            ),
            Self::Codex { account } => {
                let mut headers = json!({
                    "Authorization":"Bearer $TOKEN$",
                    "Content-Type":"application/json",
                    "User-Agent":"codex-tui/0.149.1 (Mac OS 26.5.2; arm64) iTerm.app/3.6.11 (codex-tui; 0.149.1)",
                });
                if let Some(id) = account {
                    headers["Chatgpt-Account-Id"] = json!(id);
                }
                ("https://chatgpt.com/backend-api/wham/usage", headers)
            }
        };
        client
            .post(format!("{root}/requests/api-call"))
            .json(&json!({"auth_index": index, "method": "GET", "url": url, "header": header}))
    }

    pub async fn quota(
        &self,
        client: &reqwest::Client,
        connection: &Connection,
        index: &str,
        number: usize,
    ) -> Result<Report, Problem> {
        let request = self.request(client, connection.root.as_str(), index);
        let bytes = receive(request, connection, "quota", QUOTA_BYTES).await?;
        self.report(number, &bytes, now_unix())
    }

    fn report(&self, number: usize, bytes: &[u8], now: i64) -> Result<Report, Problem> {
        let reply: Reply = parse_object(bytes)?;
        match reply.status_code {
            200..=299 => {}
            429 => {
                let wait = reply
                    .header
                    .as_object()
                    .and_then(|headers| {
                        headers
                            .iter()
                            .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
                    })
                    .and_then(|(_, values)| values[0].as_str())
                    .and_then(retry_after);
                return Err(Problem::Throttled(wait.unwrap_or(DEADLINE)));
            }
            // Provider denial is isolated, unlike denial by management.
            _ => return Err(Problem::Unavailable),
        }
        let mut report = Report::default();
        match self {
            Self::Claude(tier) => {
                let usage: ClaudeUsage = parse_object(reply.body.as_bytes())?;
                usage.append(number, &mut report);
                for meter in &mut report.windows {
                    if matches!(meter.kind, Kind::WeeklyFable) && !selectors::unique(&reply.body) {
                        meter.kind = Kind::Display(meter.kind.label());
                    }
                    // Max 20x moved to Ultra: 10x weekly, no comparable five-hour promise.
                    meter.estimated_weight = match (tier, meter.kind) {
                        (ClaudeTier::Pro, Kind::FiveHour | Kind::Weekly) => NonZeroU8::new(1),
                        (ClaudeTier::Max5, Kind::FiveHour | Kind::Weekly) => NonZeroU8::new(5),
                        (ClaudeTier::MigratedMax20, Kind::Weekly) => NonZeroU8::new(10),
                        // Both plans allow up to half their weekly capacity for Fable.
                        (ClaudeTier::Max5, Kind::WeeklyFable) => NonZeroU8::new(1),
                        (ClaudeTier::MigratedMax20, Kind::WeeklyFable) => NonZeroU8::new(2),
                        _ => None,
                    };
                }
            }
            Self::Codex { .. } => {
                let usage: CodexUsage = parse_object(reply.body.as_bytes())?;
                let limits: RateLimit = fields(usage.rate_limit)?;
                limits.append(number, &mut report, now);
                // Value preserves usable siblings but collapses duplicate keys. Require
                // unique selectors and durations on the original wire before grouping.
                if !selectors::unique(&reply.body) {
                    for meter in &mut report.windows {
                        meter.kind = Kind::Display(meter.kind.label());
                    }
                }
                // Decode independently: duplicate or malformed plan fields invalidate only
                // the estimate, not the usage reading. `prolite` is Pro 100; `pro` is Pro 200.
                let weight = serde_json::from_str::<CodexPlan>(&reply.body)
                    .ok()
                    .and_then(|plan| match plan.plan_type.as_str() {
                        "plus" => NonZeroU8::new(1),
                        "prolite" => NonZeroU8::new(5),
                        "pro" => NonZeroU8::new(10),
                        _ => None,
                    });
                for meter in &mut report.windows {
                    if matches!(meter.kind, Kind::Weekly) {
                        meter.estimated_weight = weight;
                    }
                }
            }
        }
        if report.windows.is_empty() {
            return Err(Problem::Unavailable);
        }
        Ok(report)
    }
}

// Serde also decodes structs from positional arrays. Only named fields
// are measurements, at both the management and provider boundaries.
fn parse_object<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Problem> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(Problem::Unavailable);
    }
    serde_json::from_slice(bytes).map_err(|_| Problem::Unavailable)
}

fn fields<T: DeserializeOwned>(value: Value) -> Result<T, Problem> {
    if !value.is_object() {
        return Err(Problem::Unavailable);
    }
    serde_json::from_value(value).map_err(|_| Problem::Unavailable)
}

#[derive(Deserialize)]
struct Reply {
    status_code: u16,
    #[serde(default)]
    header: Value,
    body: String,
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|v| v.is_finite())
}

fn remaining(used: &Value) -> Option<f64> {
    number(used)
        .filter(|p| (0.0..=100.0).contains(p))
        .map(|p| 100.0 - p)
}

#[derive(Deserialize)]
struct ClaudeUsage {
    five_hour: Option<Value>,
    seven_day: Option<Value>,
    iguana_necktie: Option<Value>,
    #[serde(default)]
    limits: Value,
}

impl ClaudeUsage {
    fn append(&self, number: usize, report: &mut Report) {
        report.partial |= !self.limits.is_null() && !self.limits.is_array();
        let mut push = |kind, window: &Value, percent: &Value| {
            let reset = timestamp(&window["resets_at"]);
            report.partial |= !window["resets_at"].is_null() && reset.is_none();
            report.push(number, kind, remaining(percent), reset);
        };
        for (kind, window) in [
            (Kind::FiveHour, &self.five_hour),
            (Kind::Weekly, &self.seven_day),
        ] {
            if let Some(window) = window {
                push(kind, window, &window["utilization"]);
            }
        }
        let fable = self
            .limits
            .as_array()
            .into_iter()
            .flatten()
            .filter(|limit| {
                limit["kind"]
                    .as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("weekly_scoped"))
                    && limit["scope"]["model"]["display_name"]
                        .as_str()
                        .is_some_and(|s| {
                            s.trim().eq_ignore_ascii_case("Fable")
                                || s.trim().eq_ignore_ascii_case("Fable 5")
                        })
            });
        let scoped = fable.min_by_key(|limit| {
            (
                remaining(&limit["percent"]).is_none(),
                limit["is_active"] != true,
            )
        });
        // The older Fable key can also represent a dollar credit pool.
        let legacy = self.iguana_necktie.as_ref().filter(|window| {
            ["limit_dollars", "used_dollars", "remaining_dollars"]
                .iter()
                .all(|k| window[k].is_null())
        });
        let measured = scoped.filter(|limit| remaining(&limit["percent"]).is_some());
        if let Some(limit) = measured {
            push(Kind::WeeklyFable, limit, &limit["percent"]);
        } else if let Some(window) = legacy {
            push(
                Kind::Display(Some("Weekly Fable")),
                window,
                &window["utilization"],
            );
        } else if let Some(limit) = scoped {
            push(Kind::WeeklyFable, limit, &limit["percent"]);
        }
    }
}

#[derive(Deserialize)]
struct CodexPlan {
    #[serde(alias = "planType")]
    plan_type: String,
}

#[derive(Deserialize)]
struct CodexUsage {
    #[serde(alias = "rateLimit")]
    rate_limit: Value,
}

#[derive(Deserialize)]
struct RateLimit {
    #[serde(alias = "primaryWindow")]
    primary_window: Option<Value>,
    #[serde(alias = "secondaryWindow")]
    secondary_window: Option<Value>,
}

impl RateLimit {
    fn append(self, number: usize, report: &mut Report, now: i64) {
        // A malformed measurement can still compete for the same weekly allowance.
        let windows = [self.primary_window, self.secondary_window].map(|window| {
            let window = window?;
            let seconds = match (
                window.get("limit_window_seconds"),
                window.get("limitWindowSeconds"),
            ) {
                (Some(_), Some(_)) => {
                    report.partial = true;
                    return None;
                }
                (a, b) => a.or(b).and_then(positive_integer),
            };
            Some((seconds, window))
        });
        let duplicate = matches!(&windows, [Some((Some(a), _)), Some((Some(b), _))] if a == b);
        for (seconds, window) in windows.into_iter().flatten() {
            let Ok(window) = fields::<CodexWindow>(window) else {
                report.partial = true;
                continue;
            };
            let mut kind = match seconds {
                Some(18_000) => Kind::FiveHour,
                Some(604_800) => Kind::Weekly,
                Some(2_419_200..=2_678_400) => Kind::Display(Some("Monthly")), // 28–31 days
                _ => Kind::Display(None),
            };
            if duplicate {
                kind = Kind::Display(kind.label());
            }
            let reset = window.reset(now);
            report.partial |=
                reset.is_none() && (!window.reset_at.is_null() || !window.reset_after.is_null());
            report.push(number, kind, remaining(&window.used_percent), reset);
        }
    }
}

#[derive(Deserialize)]
struct CodexWindow {
    #[serde(default, alias = "usedPercent")]
    used_percent: Value,
    #[serde(default, alias = "resetAt")]
    reset_at: Value,
    #[serde(default, rename = "reset_after_seconds", alias = "resetAfterSeconds")]
    reset_after: Value,
}

fn positive_integer(value: &Value) -> Option<i64> {
    let n = number(value)?;
    (n > 0.0 && n < i64::MAX as f64 && n.fract() == 0.0).then_some(n as i64)
}

impl CodexWindow {
    fn reset(&self, now: i64) -> Option<i64> {
        let valid = |seconds: f64| {
            let unix = seconds.floor() as i64;
            chrono::DateTime::from_timestamp(unix, 0).map(|t| t.timestamp())
        };
        let epoch = number(&self.reset_at).filter(|v| *v > 0.0).map(|v| {
            if v >= 100_000_000_000.0 {
                v / 1000.0
            } else {
                v
            }
        });
        epoch
            .and_then(valid)
            .or_else(|| timestamp(&self.reset_at))
            .or_else(|| {
                let offset = number(&self.reset_after).filter(|v| *v > 0.0)?;
                valid(now as f64 + offset)
            })
    }
}

#[cfg(test)]
#[path = "builtin_tests.rs"]
mod tests;
