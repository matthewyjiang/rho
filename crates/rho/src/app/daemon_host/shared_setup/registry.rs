//! The shareable part of the agent registry. A snapshot is also the exact
//! document against which a change was checked, not a last-good config.

use std::collections::{BTreeMap, BTreeSet};

use super::{ReadError, WriteOutcome};

use serde::{Deserialize, Serialize};

use rho_protocol::{
    methods::{
        SharedClassifier, SharedEffect, SharedRecord, SharedStatus, SharedValue, CONVERSATION_MODEL,
    },
    ClientEnvironment, ErrorCode, ModelSelection, RpcError, SettingChange, SettingEntry,
    SettingKey, SettingValue, ValueSource,
};

use crate::app::daemon_host::{auth, settings::ConfigStore};
use rho_other_agents::permission::PermissionMode;
use rho_sessions::{
    config::agent_keys::DECISION_SCREEN_ID,
    config::agent_keys::PERMISSION_CLASSIFIER_AGENT_ID,
    config::{
        agent_schema, agent_values, apply_agent_changes,
        entries::{to_item, to_json},
        parse_search_endpoint_url, resolve_document, unchosen_auth, AuthOrigin, Config,
        ConfigDocument, InternalAgentModelConfig, InternalAgentTarget, ModelKind, MODEL_LEAVES,
    },
};

const PERMISSION: &str = "behavior.permission_mode";
const AUTO_WITHOUT_CLASSIFIER: &str = "Auto permission mode needs a model that decides what is allowed. Choose a \"Permission classifier model\" first (internal_agents.permission-classifier in config.toml).";

/// Only the exceptions to one item per registry row.
fn leader(key: &str) -> &str {
    match key {
        "compaction.compact_target_percent" => "compaction.compact_threshold_percent",
        "internal_agents.permission-classifier"
        | "internal_agents.permission-classifier.reasoning" => PERMISSION,
        _ if key.starts_with("internal_agents.") => key.strip_suffix(".reasoning").unwrap_or(key),
        _ => key,
    }
}

fn endpoint(key: &str) -> bool {
    key.starts_with("web_search.") && key.ends_with("_url")
}

/// The address the value of an [`endpoint`] sets.
fn address(value: &[SettingChange]) -> Option<String> {
    match value.first() {
        Some(SettingChange::Set {
            value: SettingValue::Text(url),
            ..
        }) => Some(url.clone()),
        _ => None,
    }
}

/// Check even values that will only be forwarded. A URL can carry a saved key.
fn safe_to_store(value: &SharedValue) -> bool {
    value.iter().all(|change| match change {
        SettingChange::Set { key, value } if endpoint(key.as_str()) => {
            matches!(value, SettingValue::Text(url) if parse_search_endpoint_url(key.as_str(), url).is_ok())
        }
        SettingChange::Set { .. } | SettingChange::Reset { .. } => true,
    })
}

/// Whether `value` is a permission group no machine can use.
fn auto_without_classifier(value: &SharedValue) -> bool {
    // In key order, the mode comes first and its classifier second.
    matches!(
        value.as_slice(),
        [SettingChange::Set { key, value: SettingValue::Text(mode) }, SettingChange::Reset { .. }, ..]
            if key.as_str() == PERMISSION && *mode == PermissionMode::Auto.to_string()
    )
}

/// What config.toml itself holds for one setting, by key: also what the
/// shared value leaves out, such as a model's `auth`, or an alias that names
/// its provider. Only for undo: it stays in this machine's own state, and is
/// neither sent nor shown. No `Debug`, so that no log can show it either.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct Lines(BTreeMap<String, Option<serde_json::Value>>);

impl Lines {
    /// The lines `doc` holds for the members of `value`, and which of them
    /// it doesn't have.
    pub(super) fn of(doc: &ConfigDocument, value: &SharedValue) -> Self {
        let keys = value.iter().flat_map(|member| {
            let key = member.key().as_str();
            if key == CONVERSATION_MODEL {
                // Its table holds other settings too.
                return MODEL_LEAVES.map(|leaf| format!("{key}.{leaf}")).to_vec();
            }
            // Setting an agent's model can add or remove its whole table.
            let agent = key.starts_with("internal_agents.");
            let table = key.strip_suffix(".reasoning").filter(|_| agent);
            vec![table.unwrap_or(key).to_owned()]
        });
        Self::at(doc, keys)
    }

    /// The same lines as `doc` has them.
    fn read_again(&self, doc: &ConfigDocument) -> Self {
        Self::at(doc, self.0.keys().cloned())
    }

    fn at(doc: &ConfigDocument, keys: impl Iterator<Item = String>) -> Self {
        let lines = keys.map(|key| {
            let line = doc.get(&key).map(to_json);
            (key, line)
        });
        Self(lines.collect())
    }

    fn put_back(&self, doc: &mut ConfigDocument) -> Result<(), String> {
        for (key, line) in &self.0 {
            doc.set_item(key, line.as_ref().map(to_item).transpose()?);
        }
        Ok(())
    }
}

/// What following replaced here, for undo.
#[derive(Deserialize, Serialize)]
pub(super) struct Before {
    pub(super) lines: Lines,
    /// The Auto classifier then, whether or not these lines name it.
    classifier: Option<SharedClassifier>,
}

/// A config.toml and what it loads as.
pub(super) type Setup = (ConfigDocument, Config);

pub(super) struct Snapshot {
    pub(super) values: BTreeMap<SettingKey, SharedValue>,
    pub(super) auths: tokio::sync::OnceCell<Vec<String>>,
    doc: ConfigDocument,
    config: Config,
    excluded: BTreeSet<SettingKey>,
}

/// Never turn an unreadable document into a list of resets, or quote a
/// parser diagnostic (which may include a secret) in a shared response.
fn invalid_file() -> RpcError {
    RpcError::new(
        ErrorCode::ConfigInvalid,
        "check config.toml before sharing settings",
    )
}

fn redact_diagnostics(error: ReadError) -> ReadError {
    match error {
        ReadError::Other(ref rpc)
            if matches!(
                rpc.error_code(),
                Some(ErrorCode::ConfigInvalid | ErrorCode::InvalidParams)
            ) =>
        {
            invalid_file().into()
        }
        _ => error,
    }
}

fn change(key: SettingKey, entry: SettingEntry) -> Option<SettingChange> {
    match entry.source {
        ValueSource::Default => Some(SettingChange::Reset { key }),
        ValueSource::Global => Some(SettingChange::Set {
            key,
            value: entry.value?,
        }),
        _ => None,
    }
}

pub(super) async fn read(
    store: &ConfigStore,
    recovery: Option<&str>,
) -> Result<Snapshot, ReadError> {
    let doc = store
        .shared_document(recovery)
        .await
        .map_err(redact_diagnostics)?;
    let (config, _) = resolve_document(&doc).map_err(|_| invalid_file())?;
    let mut entries = agent_values(&doc, &config);
    let mut values = BTreeMap::<SettingKey, SharedValue>::new();
    let mut excluded = BTreeSet::new();
    let mut unresolved = BTreeSet::new();
    for spec in store.schema().schema.settings {
        if spec.per_machine || spec.read_only {
            excluded.insert(spec.key);
            continue;
        }
        let item = SettingKey::new(leader(spec.key.as_str()));
        let entry = entries.remove(&spec.key).ok_or_else(invalid_file)?;
        if let Some(member) = change(spec.key, entry) {
            values.entry(item).or_default().push(member);
        } else {
            // A partial agent model may be waiting for a conversation model.
            // Neither infer a reset nor let the rest of its group be written.
            unresolved.insert(item);
        }
    }
    values.retain(|key, _| !unresolved.contains(key));
    for value in values.values_mut() {
        value.sort_by(|a, b| a.key().cmp(b.key()));
        if !safe_to_store(value) {
            return Err(invalid_file().into());
        }
    }
    Ok(Snapshot {
        values,
        auths: tokio::sync::OnceCell::new(),
        doc,
        config,
        excluded,
    })
}

fn invalid(message: &str) -> SharedStatus {
    SharedStatus::Invalid {
        message: message.into(),
    }
}

fn classifier(agent: &InternalAgentModelConfig) -> SharedClassifier {
    let reasoning = agent.reasoning.map(|level| level.to_string());
    match &agent.target {
        InternalAgentTarget::ClaudeCli { model } => {
            let selection = ModelSelection::ClaudeCli {
                model: model.clone(),
            };
            SharedClassifier::new(selection, reasoning, /*auth*/ None)
        }
        InternalAgentTarget::Rho(rho) => {
            let selection = ModelSelection::Rho {
                provider: rho.provider.clone(),
                model: rho.model.clone(),
            };
            let mut result = SharedClassifier::new(selection, reasoning, Some(rho.auth.clone()));
            result.kind = rho.kind.map(|kind| match kind {
                ModelKind::Decision => "decision".into(),
                ModelKind::Text => "text".into(),
            });
            result.allow_threshold_percent = rho.allow_threshold_percent;
            result
        }
    }
}

fn auto_classifier(config: &Config) -> Option<SharedClassifier> {
    config
        .internal_agent_model(PERMISSION_CLASSIFIER_AGENT_ID)
        .map(classifier)
}

impl Snapshot {
    pub(super) fn setup(&self) -> Setup {
        (self.doc.clone(), self.config.clone())
    }

    /// Keep unknown settings for newer machines, but never relay a known
    /// machine-only setting.
    pub(super) fn admits(&self, record: &SharedRecord) -> bool {
        !self.excluded.contains(&record.item)
            && safe_to_store(&record.value)
            && record
                .value
                .iter()
                .all(|member| !self.excluded.contains(member.key()))
    }

    /// Validate publication against the schema, not this machine's possibly
    /// incomplete groups, sign-in choices or local classifier options.
    pub(super) fn validate_edit(
        &self,
        item: &SettingKey,
        value: &SharedValue,
    ) -> Result<(), RpcError> {
        let refused = |reason| {
            RpcError::new(ErrorCode::InvalidParams, "invalid shared settings group")
                .with_data(serde_json::json!(invalid(reason)))
        };
        let schema = agent_schema().schema;
        let keys: BTreeSet<_> = schema
            .settings
            .into_iter()
            .map(|spec| spec.key)
            .filter(|key| leader(key.as_str()) == item.as_str() && !self.excluded.contains(key))
            .collect();
        if keys.is_empty() {
            return Err(refused("this rho cannot share this setting"));
        }
        if !keys.iter().eq(value.iter().map(SettingChange::key)) {
            return Err(refused(
                "supply every setting in the group once, in key order",
            ));
        }
        if !safe_to_store(value) {
            return Err(refused(
                "use an endpoint without credentials, a query or a fragment",
            ));
        }
        if auto_without_classifier(value) {
            return Err(refused(AUTO_WITHOUT_CLASSIFIER));
        }
        // Hosts and aliases are each machine's own, so check the group with a
        // neutral model. Each machine checks the real one before using it.
        let mut neutral = value.clone();
        for member in &mut neutral {
            if let SettingChange::Set {
                value: SettingValue::Model(ModelSelection::Rho { provider, model }),
                ..
            } = member
            {
                if provider.trim().is_empty() || model.trim().is_empty() {
                    return Err(refused("choose both a provider and a model"));
                }
                *provider = "openai".into();
                *model = "target".into();
            }
        }
        let mut doc = ConfigDocument::default();
        let impossible = || refused("these settings cannot work together on any machine");
        let (config, _) = apply_agent_changes(&mut doc, &neutral).map_err(|_| impossible())?;
        Self::check_stored(&doc, &config, &neutral).map_err(|_| impossible())
    }

    /// The document and config `value` makes of the ones here.
    pub(super) fn preview(
        &self,
        item: &SettingKey,
        value: &SharedValue,
    ) -> Result<Setup, SharedStatus> {
        let current = self.values.get(item).ok_or(SharedStatus::UpdateRequired)?;
        if !current
            .iter()
            .map(SettingChange::key)
            .eq(value.iter().map(SettingChange::key))
        {
            return Err(invalid(
                "supply every setting in the group once, in key order",
            ));
        }
        if !safe_to_store(value) {
            return Err(invalid(
                "use an endpoint without credentials, a query or a fragment",
            ));
        }
        if auto_without_classifier(value) {
            return Err(invalid(AUTO_WITHOUT_CLASSIFIER));
        }
        // Use the same typed setters and cross-setting checks as config/set.
        // Unlike config/set, never accept an already broken Auto group or a
        // value the loader normalizes away: that would look like a hand edit.
        let mut doc = self.doc.clone();
        let (config, _) = apply_agent_changes(&mut doc, value)
            .map_err(|_| invalid("these settings are not valid on this machine"))?;
        // Resetting an internal agent removes its entire table. How the Auto
        // classifier decides is for a person here to change, not for others.
        for field in ["kind", "allow_threshold_percent"] {
            let path = ["internal_agents", PERMISSION_CLASSIFIER_AGENT_ID, field];
            if self.doc.get_at(&path).map(ToString::to_string)
                != doc.get_at(&path).map(ToString::to_string)
            {
                return Err(invalid(
                    "this change would discard local classifier options",
                ));
            }
        }
        if (item.as_str() == PERMISSION
            || self
                .config
                .internal_agent_model(PERMISSION_CLASSIFIER_AGENT_ID)
                .is_some())
            && config.permission_mode == PermissionMode::Auto
            && config
                .internal_agent_model(PERMISSION_CLASSIFIER_AGENT_ID)
                .is_none()
        {
            return Err(invalid(AUTO_WITHOUT_CLASSIFIER));
        }
        Self::check_stored(&doc, &config, value)?;
        Ok((doc, config))
    }

    /// What undo needs to put back `value`, the one here now.
    pub(super) fn before(&self, value: &SharedValue) -> Before {
        Before {
            lines: Lines::of(&self.doc, value),
            classifier: auto_classifier(&self.config),
        }
    }

    /// The lines here now where `before` has its own.
    pub(super) fn lines_now(&self, before: &Before) -> Lines {
        before.lines.read_again(&self.doc)
    }

    /// `current`, an edit of the setup here, with `before` put back; `None`
    /// if it would not load, or would leave Auto to a classifier nobody here
    /// agreed to: one that names no model takes the conversation model, which
    /// may be another by now.
    pub(super) fn restore(&self, current: &Setup, before: &Before) -> Option<Setup> {
        let mut doc = current.0.clone();
        before.lines.put_back(&mut doc).ok()?;
        let (config, _) = resolve_document(&doc).ok()?;
        let after = auto_classifier(&config);
        let agreed = after == before.classifier || after == auto_classifier(&current.1);
        let auto = config.permission_mode == PermissionMode::Auto;
        let stricter = config.permission_mode.restrictiveness_rank()
            < current.1.permission_mode.restrictiveness_rank();
        (!auto || agreed || stricter).then_some((doc, config))
    }

    fn check_stored(
        doc: &ConfigDocument,
        config: &Config,
        value: &SharedValue,
    ) -> Result<(), SharedStatus> {
        let mut entries = agent_values(doc, config);
        for proposed in value {
            let key = proposed.key();
            let actual = entries
                .remove(key)
                .and_then(|entry| change(key.clone(), entry));
            if actual.as_ref() != Some(proposed) {
                return Err(invalid("this machine cannot keep the selected value"));
            }
        }
        Ok(())
    }

    pub(super) async fn usable(
        &self,
        key: &SettingKey,
        value: &SharedValue,
    ) -> Result<(), SharedStatus> {
        // A value already in use is not written, so it needs no sign-in.
        if self.values.get(key) == Some(value) {
            return Ok(());
        }
        let (_, mut after) = self.preview(key, value)?;
        let conversation = after
            .conversation_model
            .as_mut()
            .filter(|_| key.as_str() == CONVERSATION_MODEL);
        // Include overrides whose missing fields were filled from the new
        // conversation model, but don't block unrelated edits on a sign-in.
        let agents = after.internal_agents.iter().filter_map(|(id, agent)| {
            let InternalAgentTarget::Rho(model) = &agent.target else {
                return None;
            };
            let selected = value.iter().any(|member| {
                member.key().as_str().strip_prefix("internal_agents.") == Some(id.as_str())
            });
            (selected || self.config.internal_agent_model(id) != Some(agent)).then_some(model)
        });
        let agents: Vec<_> = agents.collect();
        if conversation.is_none() && agents.is_empty() {
            return Ok(());
        }

        // Unlike the login picker, available modes include keyless access.
        // An inferred auth is settled as a session or run settles it; a
        // configured one is used as it is, but for a custom host's `none`,
        // which is always available and gives way to a stored key at each run.
        let available = self
            .auths
            .get_or_try_init(|| async {
                let credentials = auth::client_credentials(&ClientEnvironment::default())?;
                auth::config_and_auths(credentials)
                    .await
                    .map(|(_, modes)| modes)
            })
            .await
            .map_err(|_| invalid("could not check sign-in"))?;
        let require = |provider: &str, mode: &str| {
            if available.iter().any(|auth| auth == mode) {
                Ok(())
            } else {
                Err(SharedStatus::SignInRequired {
                    provider: provider.to_owned(),
                })
            }
        };
        if let Some(model) = conversation {
            model.settle_inferred_auth(available);
            require(&model.provider, &model.auth)?;
        }
        for model in agents {
            let auth = match model.auth_source.origin() {
                AuthOrigin::Configured => model.auth.clone(),
                AuthOrigin::Inferred => {
                    unchosen_auth(
                        &model.provider,
                        &model.model,
                        /*ran_on*/ None,
                        available,
                    )
                    .unwrap_or(&model.auth)
                    .to_owned()
                }
            };
            require(&model.provider, &auth)?;
        }
        Ok(())
    }

    /// What `value` of `item` allows here that isn't allowed now.
    pub(super) fn allows(
        &self,
        item: &SettingKey,
        value: &SharedValue,
    ) -> Result<Vec<SharedEffect>, SharedStatus> {
        let current = self.values.get(item).ok_or(SharedStatus::UpdateRequired)?;
        if current == value {
            return Ok(Vec::new());
        }
        // It holds exactly `value`, or there is no preview.
        let next = self.preview(item, value)?;
        Ok(self.setup_allows(&next, std::slice::from_ref(item)))
    }

    /// What `next`, which changes `items` of the setup here at once, allows
    /// that isn't allowed now.
    pub(super) fn setup_allows(&self, next: &Setup, items: &[SettingKey]) -> Vec<SharedEffect> {
        let (doc, after) = next;
        let mut effects = Vec::new();
        if items.iter().any(|key| endpoint(key.as_str())) {
            let mut entries = agent_values(doc, after);
            for key in items.iter().filter(|key| endpoint(key.as_str())) {
                effects.push(SharedEffect::Endpoint {
                    key: key.clone(),
                    from: self.values.get(key).and_then(|value| address(value)),
                    to: (entries.remove(key))
                        .and_then(|entry| change(key.clone(), entry))
                        .and_then(|change| address(&[change])),
                });
            }
        }
        if after.permission_mode.restrictiveness_rank()
            > self.config.permission_mode.restrictiveness_rank()
        {
            effects.push(SharedEffect::Mode {
                key: SettingKey::new(PERMISSION),
                from: self.config.permission_mode.to_string(),
                to: after.permission_mode.to_string(),
            });
        }
        // A partial classifier or screen can inherit its model, provider or
        // auth from the conversation model. Its own TOML need not have changed.
        for id in [PERMISSION_CLASSIFIER_AGENT_ID, DECISION_SCREEN_ID] {
            let from = self.config.internal_agent_model(id).map(classifier);
            let to = after.internal_agent_model(id).map(classifier);
            if from != to {
                effects.push(SharedEffect::Classifier {
                    key: SettingKey::new(format!("internal_agents.{id}")),
                    from: from.map(Box::new),
                    to: to.map(Box::new),
                });
            }
        }
        effects
    }

    /// Replaces the document this was read from with `next`.
    pub(super) async fn write(
        &self,
        store: &ConfigStore,
        next: &ConfigDocument,
        recovery: Option<&str>,
    ) -> Result<WriteOutcome, ReadError> {
        store
            .set_agent_if_unchanged(&self.doc, next, recovery)
            .await
            .map_err(redact_diagnostics)
    }
}
