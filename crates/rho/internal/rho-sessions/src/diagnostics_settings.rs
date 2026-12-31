use std::{collections::BTreeMap, path::Path};

use rho_protocol::{
    Applies, ConfigCategory, FileOnlyTable, IntegerUnit, ModelRuntime, SettingChoice, SettingKind,
    SettingSpec, SettingValue, ValueSource,
};
use serde::Serialize;

use crate::config::{agent_schema, agent_values, resolve_document, ConfigDocument, ConfigError};

const DOCS_BASE_URL: &str = "https://matthewyjiang.github.io/rho";

/// Optional category and search filters for [`render_file`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SettingsFilter<'a> {
    pub(crate) category: Option<&'a str>,
    pub(crate) query: Option<&'a str>,
}

/// Reads `path` from disk and renders saved agent settings from
/// `config_wire::agent_schema()` and `config_wire::agent_values()`.
///
/// With neither `category` nor `query`, returns a compact overview of every
/// category's keys and saved values, which keys are explicitly set in the file,
/// and file-only tables. With either filter, returns full schema details
/// (description, allowed values, default, saved value, source, and when changes
/// apply) for matching settings. If the file fails to parse or validate,
/// returns its sanitized load errors instead.
pub(crate) fn render_file(path: &Path, filter: SettingsFilter<'_>) -> Result<String, String> {
    let SettingsFilter { category, query } = filter;
    let answer = agent_schema();
    let schema = &answer.schema;

    let category_id = match category {
        Some(raw) => Some(resolve_category(&schema.categories, raw)?),
        None => None,
    };

    let display_path = rho_other_agents::paths::display(path);

    let doc = match ConfigDocument::read(path) {
        Ok(doc) => doc,
        Err(error) => {
            let message = error
                .downcast_ref::<crate::toml_text::TomlProblem>()
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{error:#}"));
            return serialize(&ErrorReport {
                path: display_path,
                errors: vec![SettingError { key: None, message }],
            });
        }
    };

    let (config, load_warnings) = match resolve_document(&doc) {
        Ok(loaded) => loaded,
        Err(errors) => {
            let errors = errors
                .into_iter()
                .map(|ConfigError { key, message }| SettingError { key, message })
                .collect();
            return serialize(&ErrorReport {
                path: display_path,
                errors,
            });
        }
    };

    let mut warnings: Vec<String> = load_warnings
        .iter()
        .map(crate::config::ConfigWarning::message)
        .collect();
    for server in &config.mcp.invalid_servers {
        warnings.push(format!("mcp.servers.{}: {}", server.identity, server.error));
    }

    let values = agent_values(&doc, &config);

    if category_id.is_none() && query.is_none() {
        let mut set_in_file = Vec::new();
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
                        let entry = values.get(&spec.key);
                        if entry.is_some_and(|entry| entry.source == ValueSource::Global) {
                            set_in_file.push(spec.key.as_str());
                        }
                        let value = entry.and_then(|entry| entry.value.as_ref());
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
        return serialize(&OverviewReport {
            path: display_path,
            categories,
            set_in_file,
            file_only,
            warnings,
            hint: format!(
                "Saved settings from config.toml (this session may still run on older values until each setting's applies moment; use action 'config' or 'info' for live session values). Pass category ({category_ids}) or query for descriptions, allowed values, defaults, source, and applies."
            ),
        });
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
            let entry = values.get(&spec.key);
            let value = entry.and_then(|entry| entry.value.as_ref());
            let source = entry.map_or(ValueSource::Default, |entry| entry.source);
            DetailedSetting {
                key: spec.key.as_str(),
                category: &spec.category,
                section: spec.section.as_deref(),
                label: &spec.label,
                help: &spec.help,
                allowed: AllowedValues::from_kind(&spec.kind, is_unlimited),
                default: display_value(spec.default.as_ref(), is_automatic),
                value: display_value(value, is_automatic),
                source,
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

    serialize(&FilteredReport {
        path: display_path,
        settings,
        file_only,
        warnings,
    })
}

fn serialize(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| error.to_string())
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
        Some(value) => DisplayValue::Value(value.clone()),
        None if is_automatic => DisplayValue::Automatic("automatic"),
        None => DisplayValue::Unset,
    }
}

#[derive(Serialize)]
struct ErrorReport {
    path: String,
    errors: Vec<SettingError>,
}

#[derive(Serialize)]
struct SettingError {
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    message: String,
}

#[derive(Serialize)]
struct OverviewReport<'a> {
    path: String,
    categories: Vec<OverviewCategory<'a>>,
    set_in_file: Vec<&'a str>,
    file_only: Vec<FileOnlyEntry<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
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
    path: String,
    settings: Vec<DetailedSetting<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    file_only: Vec<FileOnlyEntry<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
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
    source: ValueSource,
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
