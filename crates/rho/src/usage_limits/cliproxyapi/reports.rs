use std::{collections::HashMap, fmt};

use rho_protocol::LimitsWindow;
use serde::{
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::Value;

use super::{binding::safe_segment, Problem};

#[derive(Deserialize)]
struct Inventory {
    #[serde(deserialize_with = "read_files")]
    files: Files,
    has_more: Option<bool>,
    total: Option<usize>,
}

// Reduce one credential at a time. A malformed entry cannot erase other
// accounts, and even ineligible rows must participate in collision checks.
struct Entry {
    index: Option<String>,
    eligibility: Eligibility,
}

enum Eligibility {
    Disabled,
    Unsupported,
    Plugin {
        id: String,
        provider: Option<&'static str>,
    },
}

// Retain only scalar eligibility fields. Even one unrelated metadata array
// can hold millions of items inside the wire budget.
enum Projection {
    Row,
    Scalar,
}

impl<'de> DeserializeSeed<'de> for Projection {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        de.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Projection {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("credential metadata")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
        let mut row = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if matches!(self, Self::Row)
                && matches!(
                    key.as_str(),
                    "auth_index"
                        | "quota_provider"
                        | "quota_plugin_id"
                        | "supports_quota"
                        | "disabled"
                        | "status"
                        | "requires_sign_in"
                )
            {
                let value = map.next_value_seed(Self::Scalar)?;
                if row.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("ambiguous credential"));
                }
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(Value::Object(row))
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Value, S::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }
    fn visit_str<E>(self, text: &str) -> Result<Value, E> {
        Ok(Value::from(text))
    }
    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }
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
                Some(plugin) => Eligibility::Plugin {
                    id: plugin.into(),
                    provider: match entry["quota_provider"].as_str() {
                        Some("claude") => Some("Claude"),
                        Some("codex") => Some("Codex"),
                        Some("mistral") => Some("Mistral"),
                        _ => None,
                    },
                },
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
    pub provider: Option<&'static str>,
}

pub(super) struct Accounts {
    pub targets: Vec<Target>,
    pub skipped: Skipped,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Skipped {
    pub unsupported: usize,
    pub invalid: usize,
    pub ambiguous: usize,
}

#[derive(Default)]
struct Files {
    rows: usize,
    skipped: Skipped,
    retained: usize,
    by_index: HashMap<String, Option<Candidate>>,
}

struct Candidate {
    position: usize,
    plugin: String,
    provider: Option<&'static str>,
}

fn read_files<'de, D: Deserializer<'de>>(de: D) -> Result<Files, D::Error> {
    struct Listing;
    impl<'de> Visitor<'de> for Listing {
        type Value = Files;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of credentials")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Files, A::Error> {
            let mut files = Files::default();
            while let Some(entry) = seq.next_element_seed(Projection::Row)? {
                files.insert(Entry::from(entry));
                if files.retained > super::MAX_LINE_BYTES {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                    break;
                }
            }
            Ok(files)
        }
    }
    de.deserialize_seq(Listing)
}

impl Files {
    fn insert(&mut self, entry: Entry) {
        self.rows += 1;
        let Some(index) = entry.index.filter(|s| !s.trim().is_empty()) else {
            self.skipped.invalid +=
                usize::from(!matches!(entry.eligibility, Eligibility::Disabled));
            return;
        };
        // Even disabled rows can shadow the first match in the plugin handler.
        let candidate = match entry.eligibility {
            Eligibility::Disabled => None,
            Eligibility::Plugin { id, provider }
                if index.trim() == index && !index.chars().any(char::is_control) =>
            {
                Some(Candidate {
                    position: self.rows,
                    plugin: id,
                    provider,
                })
            }
            Eligibility::Plugin { .. } => {
                self.skipped.invalid += 1;
                None
            }
            Eligibility::Unsupported => {
                self.skipped.unsupported += 1;
                None
            }
        };
        if let Some(previous) = self.by_index.get_mut(index.trim()) {
            self.skipped.ambiguous +=
                usize::from(previous.is_some()) + usize::from(candidate.is_some());
            *previous = None;
        } else {
            self.retained += size_of::<(String, Option<Candidate>)>()
                + index.len()
                + candidate.as_ref().map_or(0, |c| c.plugin.len());
            self.by_index.insert(index.trim().to_owned(), candidate);
        }
    }
}

pub(super) fn accounts(bytes: &[u8]) -> Result<Accounts, Problem> {
    let inventory: Inventory = serde_json::from_slice(bytes).map_err(|_| Problem::Unsupported)?;
    let files = inventory.files;
    if files.retained > super::MAX_LINE_BYTES {
        return Err(Problem::Size {
            budget: "inventory index",
            limit: super::MAX_LINE_BYTES,
            observed: files.retained,
        });
    }
    if inventory.has_more == Some(true) || inventory.total.is_some_and(|n| n != files.rows) {
        return Err(Problem::Incomplete);
    }
    let mut targets: Vec<_> = files
        .by_index
        .into_iter()
        .filter_map(|(index, candidate)| {
            let candidate = candidate?;
            Some(Target {
                index,
                plugin: candidate.plugin,
                number: candidate.position,
                provider: candidate.provider,
            })
        })
        .collect();
    targets.sort_unstable_by_key(|t| t.number);
    for (ordinal, target) in targets.iter_mut().enumerate() {
        target.number = ordinal + 1;
    }
    Ok(Accounts {
        targets,
        skipped: files.skipped,
    })
}

pub(super) fn notice(label: String, note: String) -> LimitsWindow {
    let mut window = LimitsWindow::new(label);
    window.note = Some(note);
    window
}

#[derive(Clone, Default)]
pub(super) struct Report {
    pub partial: bool,
    pub windows: Vec<Meter>,
}

#[derive(Clone)]
pub(super) struct Meter {
    pub window: LimitsWindow,
    pub kind: Option<&'static str>,
}

fn kind(group: &Value, bucket: &Value) -> Option<&'static str> {
    [
        &bucket["description"],
        &group["displayName"],
        &bucket["window"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find_map(|name| {
        [
            "API allowance",
            "Vibe Code allowance",
            "Weekly Fable",
            "Weekly",
            "Daily",
            "Monthly",
            "5-hour",
        ]
        .into_iter()
        .find(|kind| name.eq_ignore_ascii_case(kind))
        .or(match name {
            "5h" | "five-hour" | "five_hour" => Some("5-hour"),
            "week" => Some("Weekly"),
            _ => None,
        })
    })
}

pub(super) fn report(number: usize, bytes: &[u8]) -> Result<Report, Problem> {
    let response: Value = serde_json::from_slice(bytes).map_err(|_| Problem::Unavailable)?;
    let object = response.as_object().ok_or(Problem::Unavailable)?;
    let mut sample = Report::default();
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
                sample.windows.push(Meter {
                    window: meter,
                    kind: kind(group, bucket),
                });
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
        if sample.partial
            || object.get("summary").is_some_and(|v| !v.is_array())
            || object.get("subscription").is_some_and(|v| !v.is_object())
            || object
                .get("serverTimeOffsetMs")
                .is_some_and(|v| !v.is_i64())
            || object.contains_key("error")
        {
            return Err(Problem::Unavailable);
        }
        sample.windows.push(Meter {
            window: notice(format!("Account {number}"), "no windows reported".into()),
            kind: None,
        });
    }
    Ok(sample)
}

#[cfg(test)]
#[path = "reports_tests.rs"]
mod tests;
