use std::collections::HashSet;

use rho_protocol::{LimitsOrigin, LimitsSample, LimitsWindow};
use serde::Deserialize;
use serde_json::Value;

use super::{binding::safe_segment, Problem};

#[derive(Deserialize)]
struct Inventory {
    files: Vec<Entry>,
    has_more: Option<bool>,
    total: Option<usize>,
}

// Reduce one credential at a time. A malformed entry cannot erase other
// accounts, and even ineligible rows must participate in collision checks.
#[derive(Deserialize)]
#[serde(from = "Value")]
struct Entry {
    index: Option<String>,
    eligibility: Eligibility,
}

enum Eligibility {
    Disabled,
    Unsupported,
    Plugin(String),
}

impl From<Value> for Entry {
    fn from(entry: Value) -> Self {
        let index = entry["auth_index"].as_str().map(str::to_owned);
        let eligibility = if entry["disabled"] == true
            || entry["status"] == "disabled"
            || entry["requires_sign_in"] == true
        {
            Eligibility::Disabled
        } else if entry["disabled"] == false
            && entry["supports_quota"] == true
            && entry
                .get("requires_sign_in")
                .is_none_or(|value| value == false)
            && entry.get("status").is_none_or(Value::is_string)
        {
            match entry["quota_plugin_id"]
                .as_str()
                .filter(|plugin| safe_segment(plugin))
            {
                Some(plugin) => Eligibility::Plugin(plugin.into()),
                None => Eligibility::Unsupported,
            }
        } else {
            Eligibility::Unsupported
        };
        Self { index, eligibility }
    }
}

pub(super) struct Target {
    pub index: String,
    pub plugin: String,
    pub number: usize,
}

pub(super) struct Accounts {
    pub targets: Vec<Target>,
    pub incomplete: bool,
}

pub(super) fn accounts(bytes: &[u8]) -> Result<Accounts, Problem> {
    let inventory: Inventory = serde_json::from_slice(bytes).map_err(|_| Problem::Unsupported)?;
    let files = inventory.files;
    if inventory.has_more == Some(true) || inventory.total.is_some_and(|n| n != files.len()) {
        return Err(Problem::Incomplete);
    }
    // The plugin handler resolves the first matching index, including disabled
    // credentials. Find ambiguities before filtering or starting any request.
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    for index in files.iter().filter_map(|f| f.index.as_deref()) {
        if !seen.insert(index.trim()) {
            ambiguous.insert(index.trim().to_owned());
        }
    }
    let mut targets = Vec::new();
    let mut incomplete = false;
    for file in files {
        if matches!(file.eligibility, Eligibility::Disabled) {
            continue;
        }
        let (Some(index), Eligibility::Plugin(plugin)) = (file.index, file.eligibility) else {
            incomplete = true;
            continue;
        };
        if index.is_empty()
            || index.trim() != index
            || index.chars().any(char::is_control)
            || ambiguous.contains(&index)
        {
            incomplete = true;
            continue;
        }
        targets.push(Target {
            index,
            plugin,
            number: targets.len() + 1,
        });
    }
    Ok(Accounts {
        targets,
        incomplete,
    })
}

pub(super) fn notice(label: String, note: String) -> LimitsWindow {
    let mut window = LimitsWindow::new(label);
    window.note = Some(note);
    window
}

pub(super) fn report(number: usize, bytes: &[u8]) -> Result<LimitsSample, Problem> {
    let response: Value = serde_json::from_slice(bytes).map_err(|_| Problem::Unavailable)?;
    let object = response.as_object().ok_or(Problem::Unavailable)?;
    let mut sample = LimitsSample::new(LimitsOrigin::Live, super::now_unix(), Vec::new());
    if let Some(groups) = object.get("groups") {
        for group in groups.as_array().ok_or(Problem::Unavailable)? {
            let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
                sample.partial |= !group.is_object() || group.get("buckets").is_some();
                continue;
            };
            for bucket in buckets {
                let n = sample.windows.len() + 1;
                let mut meter = LimitsWindow::new(format!("Account {number} / Window {n}"));
                meter.remaining_percent = bucket
                    .get("remainingFraction")
                    .and_then(Value::as_f64)
                    .filter(|f| (0.0..=1.0).contains(f))
                    .map(|f| f * 100.0);
                if meter.remaining_percent.is_none() {
                    meter.note = Some("unknown".into());
                    sample.partial = true;
                }
                if let Some(reset) = bucket.get("resetTime") {
                    meter.resets_at_unix = reset
                        .as_str()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|dt| dt.timestamp());
                    sample.partial |= meter.resets_at_unix.is_none();
                }
                sample.windows.push(meter);
            }
        }
    } else if !object.is_empty()
        && !object.contains_key("summary")
        && !object.contains_key("subscription")
        && !object.contains_key("serverTimeOffsetMs")
    {
        return Err(Problem::Unavailable);
    }
    if sample.windows.is_empty() {
        if sample.partial {
            return Err(Problem::Unavailable);
        }
        sample.windows.push(notice(
            format!("Account {number}"),
            "no windows reported".into(),
        ));
    }
    Ok(sample)
}

#[cfg(test)]
#[path = "reports_tests.rs"]
mod tests;
