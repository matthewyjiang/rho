use std::collections::BTreeMap;

use rho_protocol::{
    Applies, ConfigCategory, FileOnlyTable, IntegerUnit, ModelRuntime, SettingChoice, SettingEntry,
    SettingKey, SettingKind, SettingSpec, SettingValue, ValueSource,
};
use serde::Serialize;

use crate::{
    compaction::CompactionConfig,
    config::{agent_schema, agent_values, Config, ConfigDocument},
};

const DOCS_BASE_URL: &str = "https://matthewyjiang.github.io/rho";

/// Builds the live setting-value map from `config` via `config_wire::agent_values`.
pub(crate) fn snapshot(config: &Config) -> BTreeMap<SettingKey, SettingEntry> {
    agent_values(&ConfigDocument::default(), config)
}

/// Keeps the compaction entries in `values` aligned with runtime compaction updates.
pub(crate) fn update_compaction(
    values: &mut BTreeMap<SettingKey, SettingEntry>,
    config: &CompactionConfig,
) {
    let levels = config.levels.own();
    set_value(
        values,
        "compaction.auto_compact",
        Some(SettingValue::Bool(config.auto_compact)),
    );
    set_value(
        values,
        "compaction.compact_threshold_percent",
        levels.map(|percents| SettingValue::Integer(u64::from(percents.threshold))),
    );
    set_value(
        values,
        "compaction.compact_target_percent",
        levels.map(|percents| SettingValue::Integer(u64::from(percents.target))),
    );
}

fn set_value(
    values: &mut BTreeMap<SettingKey, SettingEntry>,
    key: &str,
    value: Option<SettingValue>,
) {
    let key = SettingKey::new(key);
    values.insert(
        key,
        SettingEntry {
            value,
            source: ValueSource::Default,
        },
    );
}

/// Renders agent settings from `config_wire::agent_schema()` and `values`.
///
/// With neither `category` nor `query`, returns a compact overview of every
/// category's keys and live values plus file-only tables. With either filter,
/// returns full schema details (description, allowed values, default, live
/// value, and when changes apply) for matching settings.
pub(crate) fn render(
    values: &BTreeMap<SettingKey, SettingEntry>,
    category: Option<&str>,
    query: Option<&str>,
) -> Result<String, String> {
    let answer = agent_schema();
    let schema = &answer.schema;

    let category_id = match category {
        Some(raw) => Some(resolve_category(&schema.categories, raw)?),
        None => None,
    };

    if category_id.is_none() && query.is_none() {
        let categories = schema
            .categories
            .iter()
            .map(|cat| {
                let settings = schema
                    .settings
                    .iter()
                    .filter(|spec| spec.category == cat.id)
                    .map(|spec| {
                        let is_automatic = answer.automatic.contains(&spec.key);
                        let value = values.get(&spec.key).and_then(|entry| entry.value.as_ref());
                        (spec.key.as_str(), display_value(value, is_automatic))
                    })
                    .collect();
                OverviewCategory {
                    id: &cat.id,
                    label: &cat.label,
                    settings,
                }
            })
            .collect();
        let file_only = schema.file_only.iter().map(FileOnlyEntry::from).collect();
        let category_ids = schema
            .categories
            .iter()
            .map(|cat| cat.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let report = OverviewReport {
            categories,
            file_only,
            hint: format!(
                "Pass category ({category_ids}) or query to inspect descriptions, allowed values, defaults, and when changes apply."
            ),
        };
        return serde_json::to_string_pretty(&report).map_err(|error| error.to_string());
    }

    let query_lower = query.map(str::to_ascii_lowercase);
    let settings = schema
        .settings
        .iter()
        .filter(|spec| category_id.is_none_or(|id| spec.category == id))
        .filter(|spec| query_lower.as_deref().is_none_or(|q| matches_spec(spec, q)))
        .map(|spec| {
            let is_unlimited = answer.unlimited.contains(&spec.key);
            let is_automatic = answer.automatic.contains(&spec.key);
            let value = values.get(&spec.key).and_then(|entry| entry.value.as_ref());
            DetailedSetting {
                key: spec.key.as_str(),
                category: &spec.category,
                section: spec.section.as_deref(),
                label: &spec.label,
                help: &spec.help,
                allowed: AllowedValues::from_kind(&spec.kind, is_unlimited),
                default: display_value(spec.default.as_ref(), is_automatic),
                value: display_value(value, is_automatic),
                applies: spec.applies,
                read_only: spec.read_only,
                per_machine: spec.per_machine,
            }
        })
        .collect();

    let file_only = query_lower
        .as_deref()
        .map(|q| {
            schema
                .file_only
                .iter()
                .filter(|table| matches_file_only(table, q))
                .map(FileOnlyEntry::from)
                .collect()
        })
        .unwrap_or_default();

    let report = FilteredReport {
        settings,
        file_only,
    };
    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())
}

fn resolve_category<'a>(categories: &'a [ConfigCategory], raw: &str) -> Result<&'a str, String> {
    if let Some(found) = categories
        .iter()
        .find(|cat| cat.id.eq_ignore_ascii_case(raw) || cat.label.eq_ignore_ascii_case(raw))
    {
        return Ok(&found.id);
    }
    let valid = categories
        .iter()
        .map(|cat| cat.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "unknown settings category '{raw}'; expected one of: {valid}"
    ))
}

fn matches_spec(spec: &SettingSpec, query_lower: &str) -> bool {
    contains_ignore_case(spec.key.as_str(), query_lower)
        || contains_ignore_case(&spec.label, query_lower)
        || contains_ignore_case(&spec.help, query_lower)
        || contains_ignore_case(&spec.category, query_lower)
        || spec
            .section
            .as_deref()
            .is_some_and(|section| contains_ignore_case(section, query_lower))
        || matches!(
            &spec.kind,
            SettingKind::Choice { choices }
                if choices.iter().any(|choice| {
                    contains_ignore_case(&choice.value, query_lower)
                        || contains_ignore_case(&choice.label, query_lower)
                })
        )
}

fn matches_file_only(table: &FileOnlyTable, query_lower: &str) -> bool {
    contains_ignore_case(&table.key, query_lower) || contains_ignore_case(&table.label, query_lower)
}

fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    haystack.to_ascii_lowercase().contains(needle_lower)
}

fn display_value(value: Option<&SettingValue>, is_automatic: bool) -> DisplayValue {
    match value {
        Some(SettingValue::Text(text)) => {
            DisplayValue::Value(SettingValue::Text(sanitize_text(text)))
        }
        Some(other) => DisplayValue::Value(other.clone()),
        None if is_automatic => DisplayValue::Automatic("automatic"),
        None => DisplayValue::Unset,
    }
}

/// Defense-in-depth: strips credentials, query strings, and fragments from any
/// URL value before returning it to the model, even if `Config` was constructed
/// directly without running `config_load`.
fn sanitize_text(text: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(text.trim()) else {
        return text.to_owned();
    };
    if !parsed.has_host() {
        return text.to_owned();
    }
    if parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
    {
        return text.to_owned();
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.into()
}

#[derive(Serialize)]
struct OverviewReport<'a> {
    categories: Vec<OverviewCategory<'a>>,
    file_only: Vec<FileOnlyEntry<'a>>,
    hint: String,
}

#[derive(Serialize)]
struct OverviewCategory<'a> {
    id: &'a str,
    label: &'a str,
    settings: BTreeMap<&'a str, DisplayValue>,
}

#[derive(Serialize)]
struct FilteredReport<'a> {
    settings: Vec<DetailedSetting<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    file_only: Vec<FileOnlyEntry<'a>>,
}

#[derive(Serialize)]
struct DetailedSetting<'a> {
    key: &'a str,
    category: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    section: Option<&'a str>,
    label: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    help: &'a str,
    allowed: AllowedValues<'a>,
    default: DisplayValue,
    value: DisplayValue,
    applies: Applies,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    read_only: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    per_machine: bool,
}

#[derive(Serialize)]
struct FileOnlyEntry<'a> {
    key: &'a str,
    label: &'a str,
    docs: String,
}

impl<'a> From<&'a FileOnlyTable> for FileOnlyEntry<'a> {
    fn from(table: &'a FileOnlyTable) -> Self {
        let docs = if table.docs.starts_with("http://") || table.docs.starts_with("https://") {
            table.docs.clone()
        } else {
            format!("{DOCS_BASE_URL}{}", table.docs)
        };
        Self {
            key: &table.key,
            label: &table.label,
            docs,
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum DisplayValue {
    Value(SettingValue),
    Automatic(&'static str),
    Unset,
}

#[derive(Serialize)]
#[serde(untagged)]
enum AllowedValues<'a> {
    Primitive(&'static str),
    Choices(Vec<ChoiceEntry<'a>>),
    Integer {
        kind: &'static str,
        min: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        max: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        unit: Option<IntegerUnit>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        unlimited: bool,
    },
    Model {
        kind: &'static str,
        runtimes: &'a [ModelRuntime],
    },
}

impl<'a> AllowedValues<'a> {
    fn from_kind(kind: &'a SettingKind, unlimited: bool) -> Self {
        match kind {
            SettingKind::Bool => Self::Primitive("bool"),
            SettingKind::Text => Self::Primitive("text"),
            SettingKind::Choice { choices } => {
                Self::Choices(choices.iter().map(ChoiceEntry::from).collect())
            }
            SettingKind::Integer { min, max, unit } => Self::Integer {
                kind: "integer",
                min: *min,
                max: *max,
                unit: *unit,
                unlimited,
            },
            SettingKind::Model { runtimes } => Self::Model {
                kind: "model",
                runtimes,
            },
            _ => Self::Primitive("unknown"),
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum ChoiceEntry<'a> {
    Plain(&'a str),
    Described { value: &'a str, help: &'a str },
}

impl<'a> From<&'a SettingChoice> for ChoiceEntry<'a> {
    fn from(choice: &'a SettingChoice) -> Self {
        match choice.help.as_deref() {
            Some(help) if !help.is_empty() => Self::Described {
                value: &choice.value,
                help,
            },
            _ => Self::Plain(&choice.value),
        }
    }
}
