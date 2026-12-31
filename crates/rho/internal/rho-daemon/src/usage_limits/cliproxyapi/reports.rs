use std::{collections::HashMap, fmt};

use rho_protocol::{LimitsProxyKind, LimitsProxyProvider, LimitsWindow};
use serde::{
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::Value;

use super::{binding::safe_segment, builtin::Builtin, Problem};

#[derive(Deserialize)]
struct Inventory {
    #[serde(deserialize_with = "read_files")]
    files: Files,
    has_more: Option<bool>,
    total: Option<usize>,
    error: Option<IgnoredAny>,
}

// Reduce one credential at a time. A malformed entry cannot erase other
// accounts, and even ineligible rows must participate in collision checks.
struct Entry {
    index: Option<String>,
    eligibility: Eligibility,
}

enum Eligibility {
    Disabled,
    Invalid,
    Unsupported,
    Supported(Route),
}

pub(super) enum Route {
    Builtin(Builtin),
    Plugin {
        id: String,
        provider: Option<LimitsProxyProvider>,
    },
}

impl Route {
    pub fn provider(&self) -> Option<LimitsProxyProvider> {
        match self {
            Self::Builtin(Builtin::Claude(_)) => Some(LimitsProxyProvider::Claude),
            Self::Builtin(Builtin::Codex { .. }) => Some(LimitsProxyProvider::Codex),
            Self::Plugin { provider, .. } => *provider,
        }
    }

    fn retained(&self) -> usize {
        match self {
            Self::Builtin(Builtin::Claude(_)) => 0,
            Self::Builtin(Builtin::Codex { account }) => account.as_ref().map_or(0, String::len),
            Self::Plugin { id, .. } => id.len(),
        }
    }
}

// Retain only scalar eligibility fields. Even one unrelated metadata array
// can hold millions of items inside the wire budget.
enum Projection {
    Row,
    Claims,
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
            let field = match (&self, key.as_str()) {
                (
                    Self::Row,
                    "auth_index" | "quota_provider" | "quota_plugin_id" | "supports_quota"
                    | "disabled" | "status" | "requires_sign_in" | "provider" | "type"
                    | "account_type" | "organization_type" | "rate_limit_tier",
                )
                | (Self::Row | Self::Claims, "chatgpt_account_id" | "chatgptAccountId") => {
                    Some(Self::Scalar)
                }
                (Self::Row, "id_token") => Some(Self::Claims),
                _ => None,
            };
            if let Some(field) = field {
                let value = map.next_value_seed(field)?;
                if matches!(key.as_str(), "organization_type" | "rate_limit_tier")
                    && row.contains_key(&key)
                {
                    // Ambiguous optional metadata must not change route eligibility.
                    row.insert(key, Value::Null);
                } else if row.insert(key, value).is_some() {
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
        Ok(if matches!(self, Self::Scalar) {
            Value::from(text)
        } else {
            Value::Null
        })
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

fn builtin(row: &Value) -> Eligibility {
    let Some(provider) = row
        .get("provider")
        .or_else(|| row.get("type"))
        .and_then(Value::as_str)
    else {
        return Eligibility::Unsupported;
    };
    if !provider.eq_ignore_ascii_case("claude") && !provider.eq_ignore_ascii_case("codex") {
        return Eligibility::Unsupported;
    }
    if ["type", "quota_provider"]
        .iter()
        .filter_map(|k| row.get(k))
        .any(|v| !v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(provider)))
        || row.get("account_type").is_some_and(|v| v != "oauth")
        || row.get("supports_quota").is_some_and(|v| v != false)
        || row.get("quota_plugin_id").is_some()
        || !row["auth_index"].as_str().is_some_and(safe_segment)
    {
        return Eligibility::Invalid;
    }
    if provider.eq_ignore_ascii_case("claude") {
        return Eligibility::Supported(Route::Builtin(Builtin::claude(row)));
    }
    // v8 returns decoded claims, not a JWT. The proxy expands $TOKEN$ in
    // every header value, so only accept a single unambiguous opaque ID.
    if row.get("id_token").is_some_and(|v| !v.is_object()) {
        return Eligibility::Invalid;
    }
    let mut account = None;
    for source in [row, &row["id_token"]] {
        for key in ["chatgpt_account_id", "chatgptAccountId"] {
            if let Some(value) = source.get(key) {
                let Some(id) = value.as_str().filter(|s| safe_segment(s)) else {
                    return Eligibility::Invalid;
                };
                if account.replace(id).is_some_and(|old| old != id) {
                    return Eligibility::Invalid;
                }
            }
        }
    }
    Eligibility::Supported(Route::Builtin(Builtin::Codex {
        account: account.map(str::to_owned),
    }))
}

impl From<Value> for Entry {
    fn from(entry: Value) -> Self {
        let index = entry["auth_index"].as_str().map(str::to_owned);
        let eligibility = if entry["disabled"] == true
            || entry["status"]
                .as_str()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("disabled"))
            || entry["requires_sign_in"] == true
        {
            Eligibility::Disabled
        } else if entry["disabled"] != false
            || entry
                .get("requires_sign_in")
                .is_some_and(|value| value != false)
            || entry.get("status").is_some_and(|value| !value.is_string())
        {
            Eligibility::Invalid
        } else if entry["supports_quota"] == true {
            match entry["quota_plugin_id"]
                .as_str()
                .filter(|plugin| safe_segment(plugin))
            {
                Some(plugin) => Eligibility::Supported(Route::Plugin {
                    id: plugin.into(),
                    provider: match entry["quota_provider"].as_str() {
                        Some("claude") => Some(LimitsProxyProvider::Claude),
                        Some("codex") => Some(LimitsProxyProvider::Codex),
                        Some("mistral") => Some(LimitsProxyProvider::Mistral),
                        _ => None,
                    },
                }),
                None => Eligibility::Unsupported,
            }
        } else {
            builtin(&entry)
        };
        Self { index, eligibility }
    }
}

pub(super) struct Target {
    pub index: String,
    pub route: Route,
    pub number: usize,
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
    route: Route,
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
        // Even disabled rows can shadow the first match in the proxy.
        let candidate = match entry.eligibility {
            Eligibility::Disabled => None,
            Eligibility::Supported(route)
                if index.trim() == index && !index.chars().any(char::is_control) =>
            {
                Some(Candidate {
                    position: self.rows,
                    route,
                })
            }
            Eligibility::Supported(_) | Eligibility::Invalid => {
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
                + candidate.as_ref().map_or(0, |c| c.route.retained());
            self.by_index.insert(index.trim().to_owned(), candidate);
        }
    }
}

pub(super) fn accounts(bytes: &[u8]) -> Result<Accounts, Problem> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(Problem::Unsupported);
    }
    let inventory: Inventory = serde_json::from_slice(bytes).map_err(|_| Problem::Unsupported)?;
    if inventory.error.is_some() {
        return Err(Problem::Unavailable);
    }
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
                route: candidate.route,
                number: candidate.position,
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
    pub kind: Kind,
    pub estimated_weight: Option<std::num::NonZeroU8>,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    FiveHour,
    Weekly,
    WeeklyFable,
    Display(Option<&'static str>),
}

impl Kind {
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::FiveHour => Some("5-hour"),
            Self::Weekly => Some("Weekly"),
            Self::WeeklyFable => Some("Weekly Fable"),
            Self::Display(label) => label,
        }
    }

    pub fn scope(self) -> Option<LimitsProxyKind> {
        match self {
            Self::FiveHour => Some(LimitsProxyKind::FiveHour),
            Self::Weekly => Some(LimitsProxyKind::Weekly),
            Self::WeeklyFable => Some(LimitsProxyKind::WeeklyFable),
            Self::Display(_) => None,
        }
    }
}

impl Report {
    pub fn push(&mut self, number: usize, kind: Kind, remaining: Option<f64>, reset: Option<i64>) {
        let n = self.windows.len() + 1;
        let mut window = LimitsWindow::new(format!("Account {number} / Window {n}"));
        window.remaining_percent = remaining;
        window.resets_at_unix = reset;
        if remaining.is_none() {
            window.note = Some("unknown".into());
            self.partial = true;
        }
        self.windows.push(Meter {
            window,
            kind,
            estimated_weight: None,
        });
    }
}

pub(super) fn timestamp(value: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|dt| dt.timestamp())
}

fn kind(group: &Value, bucket: &Value) -> Option<&'static str> {
    [
        &bucket["window"],
        &bucket["description"],
        &group["displayName"],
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
                let remaining = bucket
                    .get("remainingFraction")
                    .and_then(Value::as_f64)
                    .filter(|f| (0.0..=1.0).contains(f))
                    .map(|f| f * 100.0);
                let reset = bucket.get("resetTime").and_then(timestamp);
                sample.partial |= bucket.get("resetTime").is_some() && reset.is_none();
                sample.push(number, Kind::Display(kind(group, bucket)), remaining, reset);
            }
        }
    } else if !object.is_empty()
        && !object.contains_key("summary")
        && !object.contains_key("subscription")
        && !object.contains_key("serverTimeOffsetMs")
    {
        return Err(Problem::Unavailable);
    }
    if sample.windows.is_empty()
        && (sample.partial
            || object.get("summary").is_some_and(|v| !v.is_array())
            || object.get("subscription").is_some_and(|v| !v.is_object())
            || object
                .get("serverTimeOffsetMs")
                .is_some_and(|v| !v.is_i64())
            || object.contains_key("error"))
    {
        return Err(Problem::Unavailable);
    }
    Ok(sample)
}

#[cfg(test)]
#[path = "reports_tests.rs"]
mod tests;
