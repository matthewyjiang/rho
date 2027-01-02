//! Loading `config.toml` into [`Config`] and saving changes back.
//!
//! Scalar settings go through the registry ([`AGENT_SETTINGS`]); the
//! structured tables in [`FILE_ONLY`] keep their serde types and are edited
//! by hand. Cross-field rules (alias targets, provider profiles, the
//! compaction pair) run once every key has loaded.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, PoisonError},
};

use serde::Deserialize;
use toml_edit::{Array, Item, Value};

use rho_other_agents::claude_runtime::models::CLAUDE_CLI_RUNTIME_KEY;
use {
    crate::{config::mcp::McpConfig, model_aliases::ModelAliases},
    rho_providers::model::favorites::{favorite_model_values, normalized_favorite_models},
    rho_providers::reasoning::ReasoningLevel,
};

use super::{
    document::{encode_table, rendered, ConfigDocument},
    filled_in_auth, from_2x,
    provider_config::{PartialProviderConfigs, PersistedProviderConfigs},
    registry::AGENT_SETTINGS,
    setting::{load_settings, save_settings, unknown_keys, AnySetting, ConfigError},
    AuthSource, CompactionPercents, Config, InternalAgentModelConfig, InternalAgentTarget,
    ModelKind,
};

/// The table that named a program for each Git host until Rho 4.0. Extensions
/// replace it. It stays in the file, which Rho 3.46 still reads.
const REMOVED_FORGES: &str = "forges";

/// Non-fatal issue found while loading config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigWarning {
    Normalized {
        key: &'static str,
        /// Whose value it was, never the value: a log gets this too.
        from: String,
        to: String,
    },
    /// A `[providers.custom.<name>]` table for the same host as a built-in
    /// provider that later took its name. The built-in serves it now, so the
    /// table is skipped.
    ShadowedCustomProvider { name: String },
    /// [`REMOVED_FORGES`] is there. Its hosts may be private, and `rho
    /// settings` shows this too, so it names none.
    RemovedForges,
    /// A key this Rho doesn't know, such as one a newer Rho wrote. It is
    /// ignored and stays in the file.
    UnknownKey {
        /// The key and where it is, without its value.
        placed: String,
    },
    /// A key that has another name now. It is ignored and stays in the file.
    RenamedKey {
        /// The key and where it is, without its value.
        placed: String,
        name: &'static str,
    },
}

impl ConfigWarning {
    pub fn message(&self) -> String {
        match self {
            Self::Normalized { key, from, to } => {
                format!("config `{key}` value {from} is unsupported; using {to}")
            }
            Self::ShadowedCustomProvider { name } => format!(
                "config `providers.custom.{name}` is ignored: {name} is now a built-in provider; remove the table"
            ),
            Self::RemovedForges => "config `[forges]` no longer works; see https://matthewyjiang.github.io/rho/moving-to-4/files#git-hosts".to_owned(),
            Self::UnknownKey { placed } => {
                format!("ignoring {placed}; it may be misspelled or from a newer Rho")
            }
            Self::RenamedKey { placed, name } => {
                format!("ignoring {placed}; rename it to `{name}`")
            }
        }
    }
}

/// A hand-edited structured table (or list) and how it saves.
struct FileOnly {
    key: &'static str,
    label: &'static str,
    /// The docs page, from the docs site root, that describes the table.
    docs: &'static str,
    /// The item to write; `None` removes the key.
    encode: fn(&Config) -> anyhow::Result<Option<Item>>,
}

/// Keys that keep their own serde types instead of registry rows. Loading
/// each is spelled out in [`resolve`].
const FILE_ONLY: [FileOnly; 9] = [
    FileOnly {
        key: "model.aliases",
        label: "Model aliases",
        docs: "/configuration#model-aliases",
        encode: |config| non_empty(&config.model_aliases, ModelAliases::is_empty),
    },
    FileOnly {
        key: "model.favorite_models",
        label: "Favorite models",
        docs: "/configuration#common-settings",
        encode: |config| {
            Ok((!config.favorite_models.is_empty()).then(|| {
                Item::Value(Value::Array(Array::from_iter(
                    config.favorite_models.iter().map(String::as_str),
                )))
            }))
        },
    },
    FileOnly {
        key: "internal_agents",
        label: "Internal agent models",
        docs: "/configuration#internal-agent-models",
        encode: |config| {
            let entries = config
                .waiting_internal_agents
                .iter()
                .map(|(id, entry)| (id.as_str(), InternalAgentEntry::Waiting(entry)))
                .chain(config.internal_agents.iter().map(|(id, selection)| {
                    let persisted = PersistedInternalAgent::new(selection, &config.model_aliases);
                    (id.as_str(), InternalAgentEntry::Selection(persisted))
                }))
                .collect::<BTreeMap<_, _>>();
            non_empty(&entries, BTreeMap::is_empty)
        },
    },
    FileOnly {
        key: "providers",
        label: "Provider profiles",
        docs: "/providers/openai-compatible",
        encode: |config| {
            non_empty(
                &PersistedProviderConfigs::from(&config.providers),
                PersistedProviderConfigs::is_empty,
            )
        },
    },
    FileOnly {
        key: "mcp",
        label: "MCP servers",
        docs: "/integrations/mcp#configuration-source-and-precedence",
        encode: |config| non_empty(&config.mcp, McpConfig::is_empty),
    },
    FileOnly {
        key: "openapi",
        label: "OpenAPI sources",
        docs: "/integrations/openapi",
        encode: |config| {
            non_empty(
                &config.openapi,
                crate::config::openapi::OpenApiConfig::is_empty,
            )
        },
    },
    FileOnly {
        key: "browser",
        label: "Browser",
        docs: "/configuration#browser",
        encode: |config| {
            non_empty(
                &config.browser,
                crate::browser::config::BrowserConfig::is_empty,
            )
        },
    },
    FileOnly {
        key: "runtime_defaults",
        label: "Runtime defaults",
        docs: "/configuration#runtime-defaults",
        encode: |config| non_empty(&config.runtime_defaults, BTreeMap::is_empty),
    },
    FileOnly {
        key: "prompt_templates",
        label: "Prompt templates",
        docs: "/configuration#prompt-templates",
        encode: |config| non_empty(&config.prompt_templates, BTreeMap::is_empty),
    },
];

fn non_empty<T: serde::Serialize>(
    value: &T,
    is_empty: fn(&T) -> bool,
) -> anyhow::Result<Option<Item>> {
    if is_empty(value) {
        return Ok(None);
    }
    encode_table(value).map(Some)
}

/// Whether `key` lies inside a file-only table. Registry rows there (the
/// internal-agent model leaves) describe the setting for clients; the
/// table's own loader reads and writes it.
fn in_file_only_table(key: &str) -> bool {
    FILE_ONLY.iter().any(|table| {
        key.strip_prefix(table.key)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

fn registry_rows() -> Vec<&'static dyn AnySetting<Config>> {
    AGENT_SETTINGS
        .iter()
        .copied()
        .filter(|setting| !in_file_only_table(setting.key()))
        .collect()
}

/// The tables `config.toml` keeps that only a hand edit changes.
pub(super) fn file_only_tables() -> Vec<rho_protocol::FileOnlyTable> {
    FILE_ONLY
        .iter()
        .map(|table| rho_protocol::FileOnlyTable {
            key: table.key.into(),
            label: table.label.into(),
            docs: table.docs.into(),
        })
        .collect()
}

/// Warns of each once in this process, however often it reads the file.
pub fn emit_warnings(path_display: &str, warnings: &[ConfigWarning]) {
    static SAID: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    for warning in warnings {
        let warning = format!("{path_display}: {}", warning.message());
        let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
        if said.insert(warning.clone()) {
            crate::stdio::warn(&warning);
        }
    }
}

/// One error listing every problem, one per line.
pub(super) fn errors_error(errors: &[ConfigError]) -> anyhow::Error {
    anyhow::anyhow!(errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Whether `doc` loads, or every problem that keeps it from loading, one
/// per line.
pub fn check_loads(doc: &ConfigDocument) -> Result<(), String> {
    resolve(doc)
        .map(drop)
        .map_err(|errors| errors_error(&errors).to_string())
}

/// Whether `doc` holds only keys rho knows, with values it takes, looked at alone.
/// Unlike [`resolve`] it registers no provider and reads no model cache, so it
/// may look at a file that is still being saved.
pub(super) fn has_valid_entries(doc: &ConfigDocument) -> bool {
    let unknown = |warning: &ConfigWarning| matches!(warning, ConfigWarning::UnknownKey { .. });
    read_entries(doc).is_ok_and(|entries| !entries.warnings.iter().any(unknown))
}

/// What the keys of a file say, before what concerns more than one of them or
/// needs the model cache.
struct Entries {
    config: Config,
    internal_agents: BTreeMap<String, PartialInternalAgent>,
    warnings: Vec<ConfigWarning>,
}

fn read_entries(doc: &ConfigDocument) -> Result<Entries, Vec<ConfigError>> {
    let mut config = Config::default();
    let file_only_keys = FILE_ONLY.map(|table| table.key);
    // Older files can keep the removed setting without advertising or rewriting it.
    let mut non_registry_keys = Vec::from(file_only_keys);
    non_registry_keys.push("behavior.rtk");
    non_registry_keys.push(REMOVED_FORGES);
    // Read by the model catalog, as `models.toml` is.
    non_registry_keys.push("models");
    let (mut warnings, mut errors) = unknown_keys(
        doc,
        AGENT_SETTINGS,
        &non_registry_keys,
        /*renamed*/ &[],
    );
    warnings.extend(
        doc.get(REMOVED_FORGES)
            .map(|_| ConfigWarning::RemovedForges),
    );
    load_settings(&registry_rows(), doc, &mut config, &mut errors);

    let mut internal_agents = None;
    for key in file_only_keys {
        let Some(item) = doc.get(key) else {
            continue;
        };
        let loaded = match key {
            "model.aliases" => match misfit_alias(item) {
                Some((name, reason)) => Err(doc.placed(&["model", "aliases", name], reason)),
                None => doc
                    .decode(key, item)
                    .map(|aliases| config.model_aliases = aliases),
            },
            "model.favorite_models" => favorite_models(item)
                .map(|models| config.favorite_models = models)
                .map_err(|reason| doc.placed(&["model", "favorite_models"], reason)),
            "internal_agents" => doc
                .decode::<BTreeMap<String, PartialInternalAgent>>(key, item)
                .map(|entries| internal_agents = Some(entries)),
            "providers" => doc
                .decode::<PartialProviderConfigs>(key, item)
                .and_then(|providers| {
                    if let Some(name) = providers.misnamed_host() {
                        return Err(doc.placed_name(
                            &["providers", "custom", name],
                            "a custom provider's name must be lowercase letters, digits, and hyphens, starting with a letter",
                        ));
                    }
                    config
                        .providers
                        .apply(providers, &mut warnings)
                        .map_err(|ConfigError { key, message }| match key {
                            Some(key) => {
                                let path = key.split('.').collect::<Vec<_>>();
                                format!("{key} {}", doc.placed(&path, message))
                            }
                            None => message,
                        })
                }),
            "mcp" => doc.decode(key, item).map(|mut mcp: McpConfig| {
                place_invalid_servers(doc, &mut mcp);
                config.mcp = mcp;
            }),
            "openapi" => doc
                .decode(key, item)
                .map(|openapi| config.openapi = openapi),
            "browser" => doc
                .decode(key, item)
                .map(|browser| config.browser = browser),
            "runtime_defaults" => doc.decode(key, item).map(|defaults| config.runtime_defaults = defaults),
            "prompt_templates" => doc.decode(key, item).and_then(|templates| {
                crate::prompt_templates::validate(&templates).map_err(|misfit| {
                    doc.placed_name(&["prompt_templates", &misfit.name], misfit.reason)
                })?;
                config.prompt_templates = templates;
                Ok(())
            }),
            other => unreachable!("FILE_ONLY lists {other} without a loader"),
        };
        if let Err(message) = loaded {
            errors.push(ConfigError::at(key, message));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Entries {
        config,
        internal_agents: internal_agents.unwrap_or_default(),
        warnings,
    })
}

/// The config `doc` describes, or every problem that keeps it from loading.
/// One Rho 2.x saved never loads: its keys would be ignored as unknown, the
/// permission mode included.
/// Registers its custom providers for the whole process.
pub fn resolve(doc: &ConfigDocument) -> Result<(Config, Vec<ConfigWarning>), Vec<ConfigError>> {
    if let Some(from_2x) = from_2x("config.toml", /*file*/ None, doc) {
        return Err(vec![ConfigError::unkeyed(from_2x)]);
    }
    let Entries {
        mut config,
        internal_agents,
        mut warnings,
    } = read_entries(doc)?;
    config.favorite_models =
        favorite_model_values(&normalized_favorite_models(&config.favorite_models));
    let mut errors = Vec::new();

    // The setting is named in the message: a client shows `key` errors at
    // the setting, and these concern more than one.
    let cross_field = |result: Result<(), ConfigError>, errors: &mut Vec<ConfigError>| {
        if let Err(ConfigError { key, message }) = result {
            errors.push(ConfigError::unkeyed(match key {
                Some(key) => {
                    let path = key.split('.').collect::<Vec<_>>();
                    format!("`{key}`: {}", doc.placed(&path, message))
                }
                None => message,
            }));
        }
    };
    cross_field(config.validate_model_aliases(), &mut errors);
    cross_field(config.resolve_model_alias(), &mut errors);
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut waiting = BTreeMap::new();
    config.internal_agents = internal_agents
        .into_iter()
        .filter_map(|(id, entry)| {
            if id == REMOVED_GOAL_JUDGE_ID {
                return None;
            }
            if catalog_entry_cannot_override(&id, &entry, &config.model_aliases) {
                warnings.push(ConfigWarning::Normalized {
                    key: "internal_agents",
                    from: format!("for agent '{id}'"),
                    to: "no override; a catalog agent's entry must name a Rho provider and model"
                        .into(),
                });
                return None;
            }
            match internal_agent_selection(&id, entry.clone(), &config, &mut warnings) {
                Some(selection) => Some((id, selection)),
                None => {
                    waiting.insert(id, entry);
                    None
                }
            }
        })
        .collect();
    config.waiting_internal_agents = waiting;
    cross_field(config.resolve_internal_agent_model_aliases(), &mut errors);
    cross_field(config.normalize_provider_profiles(), &mut errors);
    let compaction = config.compaction_levels().own();
    if let Some(CompactionPercents { threshold, target }) =
        compaction.filter(|percents| percents.target >= percents.threshold)
    {
        // The file may set only one of the two, so the other's is said.
        let default = |key: &str, percent| match doc.get(key) {
            Some(_) => String::new(),
            None => format!("; {key} is unset, so {percent}"),
        };
        let target = default("compaction.compact_target_percent", target);
        let threshold = default("compaction.compact_threshold_percent", threshold);
        errors.push(ConfigError::at(
            "compaction.compact_target_percent",
            doc.placed(
                &["compaction", "compact_target_percent"],
                format!("must be below compaction.compact_threshold_percent{threshold}{target}"),
            ),
        ));
    }
    if errors.is_empty() {
        config.record_file_auth();
        Ok((config, warnings))
    } else {
        Err(errors)
    }
}

/// The first alias in `[model.aliases]`, as `item` holds it, that does not
/// load, and why.
fn misfit_alias(item: &Item) -> Option<(&str, String)> {
    item.as_table_like()?.iter().find_map(|(name, target)| {
        let entry = BTreeMap::from([(name.to_owned(), target.as_str()?.to_owned())]);
        ModelAliases::from_entries(entry)
            .err()
            .map(|reason| (name, reason))
    })
}

/// Says where in `doc` each server that does not load is, and which setting
/// of it is wrong. One whose name is what is wrong loses the name: it may be a
/// URL with a login in it.
fn place_invalid_servers(doc: &ConfigDocument, mcp: &mut McpConfig) {
    let mut misnamed = 0;
    for server in &mut mcp.invalid_servers {
        let path = ["mcp", "servers", &server.identity];
        if crate::config::mcp::validate::validate_identity(&server.identity).is_err() {
            misnamed += 1;
            server.error = doc.placed_name(&path, &server.error);
            server.identity = format!("(misnamed {misnamed})");
            continue;
        }
        let wrong = doc
            .get_at(&path)
            .and_then(super::mcp_servers::wrong_setting);
        server.error = match &wrong {
            Some(wrong) => {
                let path = ["mcp", "servers", &server.identity, wrong.name.as_str()];
                if wrong.unknown {
                    doc.placed_name(&path, &wrong.reason)
                } else {
                    doc.placed(&path, &wrong.reason)
                }
            }
            None => doc.placed_name(&path, &server.error),
        };
    }
}

fn favorite_models(item: &Item) -> Result<Vec<String>, String> {
    let not_a_list = || "must be a list of model references".to_owned();
    item.as_array()
        .ok_or_else(not_a_list)?
        .iter()
        .map(|value| value.as_str().map(str::to_owned).ok_or_else(not_a_list))
        .collect()
}

/// Writes to `doc` every value that differs between `before` and `after`,
/// leaving every other line of the file as written.
pub(super) fn save_diff(
    before: &Config,
    after: &Config,
    doc: &mut ConfigDocument,
) -> anyhow::Result<()> {
    save_settings(&registry_rows(), before, after, doc);
    for table in &FILE_ONLY {
        let new = (table.encode)(after)?;
        let old = (table.encode)(before)?;
        if rendered(old.as_ref()) != rendered(new.as_ref()) {
            doc.set_item(table.key, new);
        }
    }
    Ok(())
}

/// On-disk form of one `[internal_agents.<id>]` entry.
///
/// `runtime` is omitted for Rho selections. A `claude-cli` entry carries
/// only the pass-through model: it has no Rho provider and no Rho auth.
#[derive(serde::Serialize)]
struct PersistedInternalAgent<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<ModelKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_threshold_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningLevel>,
}

impl<'a> PersistedInternalAgent<'a> {
    fn new(selection: &'a InternalAgentModelConfig, aliases: &'a ModelAliases) -> Self {
        match &selection.target {
            InternalAgentTarget::Rho(rho) => Self {
                runtime: None,
                provider: Some(rho.provider.as_str()),
                model: Some(match selection.current_alias(aliases) {
                    Some(alias) => format!("@{alias}"),
                    None => rho.model.clone(),
                }),
                auth: rho.configured_auth(),
                kind: rho.kind,
                allow_threshold_percent: rho.allow_threshold_percent,
                reasoning: selection.reasoning,
            },
            InternalAgentTarget::ClaudeCli { model } => Self {
                runtime: Some(CLAUDE_CLI_RUNTIME_KEY),
                provider: None,
                model: model.clone(),
                auth: None,
                kind: None,
                allow_threshold_percent: None,
                reasoning: selection.reasoning,
            },
        }
    }
}

/// One `[internal_agents.<id>]` entry as the file writes it. An entry that
/// fills in from the conversation model while none is set up is kept so
/// (`Config::waiting_internal_agents`), and written back as it was.
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PartialInternalAgent {
    /// `rho` (default) or `claude-cli`.
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth: Option<String>,
    /// How a decision-model entry asks its model; see [`ModelKind`].
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<ModelKind>,
    /// The P(allow) percent at which a decision-model permission screen
    /// allows. Range-checked where the screen is built, so a bad value names
    /// its limit instead of failing the whole config load.
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_threshold_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningLevel>,
}

/// An `[internal_agents.<id>]` entry as a write keeps it.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum InternalAgentEntry<'a> {
    Selection(PersistedInternalAgent<'a>),
    /// Waiting for a conversation model to fill in from, as the file had it.
    Waiting(&'a PartialInternalAgent),
}

/// The internal agent that judged `/goal`, removed in Rho 3. Config files
/// written before then may still hold its table, the 2.x full example's
/// empty one included, so config load drops it without a warning instead of
/// reading it as a catalog agent's entry.
const REMOVED_GOAL_JUDGE_ID: &str = "goal-judge";

/// Whether an entry for a catalog agent (an id Rho does not reserve, such
/// as a plugin agent's) fails to name an explicit Rho provider and model.
/// A `@alias` model whose target names a provider names both.
/// Such an entry replaces the model the agent's file names, so the
/// conversation-model fallback internal agents use would swap models nobody
/// asked to swap; config load drops it instead.
fn catalog_entry_cannot_override(
    id: &str,
    group: &PartialInternalAgent,
    aliases: &ModelAliases,
) -> bool {
    let catalog = crate::config::agent_keys::validate_agent_id(id).is_ok()
        && crate::config::agent_keys::ReservedId::of(id).is_none();
    let rho = matches!(
        group.runtime.as_deref(),
        None | Some(crate::config::RHO_RUNTIME_KEY)
    );
    // An undefined alias counts as named, so alias resolution fails the load
    // loudly instead of this check dropping the entry.
    let alias_names_provider = |model: &str| {
        aliases
            .resolve(model)
            .map_or(true, |resolved| resolved.provider.is_some())
    };
    let names_model = match (&group.provider, group.model.as_deref()) {
        (Some(_), Some(_)) => true,
        (None, Some(model)) => model.starts_with('@') && alias_names_provider(model),
        (_, None) => false,
    };
    catalog && !(rho && names_model)
}

/// Builds one internal-agent selection, filling Rho defaults from the
/// conversation model.
///
/// An unusable `runtime` value falls back to the whole conversation selection
/// rather than failing the config load, and Rho-only keys on a `claude-cli`
/// entry are reported instead of silently dropped. `None` for an entry that
/// would fill in from the conversation model while it is unset: the agent
/// has no model of its own until someone chooses one.
fn internal_agent_selection(
    id: &str,
    group: PartialInternalAgent,
    cfg: &Config,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<InternalAgentModelConfig> {
    let runtime = internal_agent_runtime_key(id, group.runtime.as_deref(), warnings);
    let mut selection = match runtime {
        InternalAgentRuntimeKey::Rho => {
            // An `@alias` that names a provider names the entry's.
            let provider = group.provider.or_else(|| {
                let alias = group.model.as_deref()?.strip_prefix('@')?;
                cfg.model_aliases.get(alias)?.provider.clone()
            });
            let (provider, model) = match (provider, group.model) {
                (Some(provider), Some(model)) => (provider, model),
                (provider, model) => {
                    let chosen = conversation_model_to_fill(id, cfg, warnings)?;
                    (
                        provider.unwrap_or_else(|| chosen.provider.clone()),
                        model.unwrap_or_else(|| chosen.model.clone()),
                    )
                }
            };
            let (auth, source) = match group.auth {
                Some(auth) => (auth, AuthSource::Entry),
                None => filled_in_auth(&provider, cfg.conversation_model.as_ref()),
            };
            let mut selection = InternalAgentModelConfig::on_rho(provider, model, auth, source);
            if let InternalAgentTarget::Rho(rho) = &mut selection.target {
                rho.kind = group.kind;
                rho.allow_threshold_percent = group.allow_threshold_percent;
            }
            selection
        }
        // A rejected runtime takes the whole entry with it. Provider, model,
        // and auth were written to work together under the runtime we are not
        // using, so keeping any one of them risks a pairing no runtime asked
        // for - a conversation model routed through the entry's credentials.
        InternalAgentRuntimeKey::Rejected => {
            let chosen = conversation_model_to_fill(id, cfg, warnings)?;
            let (auth, source) = filled_in_auth(&chosen.provider, Some(chosen));
            InternalAgentModelConfig::on_rho(
                chosen.provider.clone(),
                chosen.model.clone(),
                auth,
                source,
            )
        }
        InternalAgentRuntimeKey::ClaudeCli => {
            for (key, value) in [
                ("internal_agents.provider", group.provider),
                ("internal_agents.auth", group.auth),
            ] {
                if value.is_some() {
                    warnings.push(ConfigWarning::Normalized {
                        key,
                        from: format!("for agent '{id}'"),
                        to: format!(
                            "no value; [internal_agents.{id}] runtime claude-cli has no Rho provider or auth"
                        ),
                    });
                }
            }
            InternalAgentModelConfig::claude_cli(group.model)
        }
    };
    // `reasoning` is Rho vocabulary on both runtimes, so it survives either way.
    selection.reasoning = group.reasoning;
    Some(selection)
}

/// The conversation model internal agent `id`'s entry fills in from, or,
/// while none is set up, a warning that the entry waits for one.
fn conversation_model_to_fill<'a>(
    id: &str,
    cfg: &'a Config,
    warnings: &mut Vec<ConfigWarning>,
) -> Option<&'a crate::config::ConversationModel> {
    let chosen = cfg.conversation_model.as_ref();
    if chosen.is_none() {
        warnings.push(ConfigWarning::Normalized {
            key: "internal_agents",
            from: format!("for agent '{id}'"),
            to: "no override until a conversation model is set up, which the entry fills in from"
                .into(),
        });
    }
    chosen
}

/// Reads the `runtime` key of one `[internal_agents.<id>]` entry, reporting
/// every value it cannot honor.
fn internal_agent_runtime_key(
    id: &str,
    runtime: Option<&str>,
    warnings: &mut Vec<ConfigWarning>,
) -> InternalAgentRuntimeKey {
    let to = match runtime {
        None | Some(crate::config::RHO_RUNTIME_KEY) => return InternalAgentRuntimeKey::Rho,
        Some(CLAUDE_CLI_RUNTIME_KEY)
            if crate::config::agent_keys::internal_agent_accepts_claude_runtime(id) =>
        {
            return InternalAgentRuntimeKey::ClaudeCli
        }
        Some(CLAUDE_CLI_RUNTIME_KEY) => format!(
            "\"{}\" with the conversation selection; agent '{id}' cannot delegate",
            crate::config::RHO_RUNTIME_KEY
        ),
        Some(_) => format!(
            "\"{}\" with the conversation selection",
            crate::config::RHO_RUNTIME_KEY
        ),
    };
    warnings.push(ConfigWarning::Normalized {
        key: "internal_agents.runtime",
        from: format!("for agent '{id}'"),
        to,
    });
    InternalAgentRuntimeKey::Rejected
}

/// Parsed `runtime` key for an internal-agent entry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InternalAgentRuntimeKey {
    Rho,
    ClaudeCli,
    /// A value we cannot honor. Runs on Rho with the conversation provider,
    /// model, and auth, ignoring every override on the entry.
    Rejected,
}

#[cfg(test)]
#[path = "config_load_tests.rs"]
mod tests;
