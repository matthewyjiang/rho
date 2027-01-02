//! The daemon's settings (#1720): the agent's `config.toml` and each
//! client's `clients/<name>.toml`, read, changed, and watched over
//! `rho/config/*`.
//!
//! The store reads a file on every touch: each config request, each session
//! open, and each turn start. Its `stat` alone can miss an edit, so the text
//! is compared, and only text that differs from the last read is loaded and
//! published. A file that stops loading publishes its errors and
//! leaves its last good values in force for turns and for sessions opened
//! only to read; the next touch reads it again. Nothing polls, so a client
//! sitting on a settings screen sees a hand edit on its next request.
//!
//! A session that opens to run takes the config only while the file loads
//! ([`ConfigStore::config_to_open`]), and fails otherwise, rather than run
//! on the last good values: a session opened after an edit never runs on
//! the config before it. A read just after someone else changed the file
//! waits until it stops changing ([`rho_sessions::settled_file`]); one still
//! changing then fails such an open too, and leaves turns the last good
//! values.
//!
//! A change reaches the agent when its setting says (`applies`):
//! `agent_concurrency` resizes the subagent budget as it is published, the
//! advisor and compaction settings reach each loaded session at its next
//! turn (`sessions::turn`), and the rest reach sessions opened later.

mod clients;
mod file;
mod mcp;
mod shared;

pub(super) use mcp::AppliedMcpEdit;
pub(super) use shared::{SnapshotError, WriteOutcome};
mod tables;
mod writer_run;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use rho_protocol::{
    ConfigError as WireError, ConfigGetParams, ConfigGetResponse, ConfigLayer, ConfigNamespace,
    ConfigRegisterParams, ConfigRegisterResponse, ConfigRevision, ConfigSchemaAnswer,
    ConfigSetParams, ConfigSetResponse, ConfigWatch, ErrorCode, RpcError, SettingKey,
};
use tokio::sync::watch;

use self::{
    clients::Clients,
    file::{Contents, Edit},
    writer_run::WriterRun,
};
use rho_sessions::{
    app::agent_concurrency::AgentConcurrency,
    config::{
        agent_revision, agent_schema, agent_values, apply_agent_changes, apply_config_edit,
        check_loads, from_2x, resolve_document, ChangeError, Config, ConfigDocument, ConfigError,
    },
};

/// The daemon's settings, shared by its requests and its sessions.
pub(super) struct ConfigStore {
    agent_path: PathBuf,
    schema: ConfigSchemaAnswer,
    /// Serializes reads and writes of `config.toml`.
    agent: tokio::sync::Mutex<AgentFile>,
    /// What `config.toml` held at the last read, once that is published;
    /// `None` before the first, and after one that found it still being
    /// saved.
    seen: Mutex<Option<Contents>>,
    agent_state: watch::Sender<Arc<ConfigGetResponse>>,
    pub(super) shared_changed: watch::Sender<()>,
    /// The last config that loaded, which turns read and sessions open to
    /// read with; `None` until one has.
    agent_config: Mutex<Option<Arc<Config>>>,
    /// Sized by `behavior.agent_concurrency` as each config is published.
    concurrency: AgentConcurrency,
    clients: Clients,
}

/// What the store knows of `config.toml` past its published state.
#[derive(Default)]
struct AgentFile {
    /// When a read last gave up on a file still being saved; `None` once
    /// one did not.
    saving_at: Option<Instant>,
    run: WriterRun,
}

/// Why `config.toml` gave no config, with the errors of the read that
/// decided it.
#[derive(Debug, thiserror::Error)]
pub(super) enum ConfigUnloaded {
    #[error("invalid config file {path}:\n{errors}")]
    Invalid { path: String, errors: String },
    /// Rho 2.x wrote it, as the message says.
    #[error("{0}")]
    From2x(String),
    /// Someone else is still saving it.
    #[error("{}", file::still_saving(path))]
    Saving { path: String },
}

impl ConfigStore {
    /// The settings of the home `rho_home`, whose agent config sizes
    /// `concurrency`. Reads `config.toml` once now.
    pub(super) fn new(rho_home: &Path, concurrency: AgentConcurrency) -> Self {
        let store = Self {
            agent_path: rho_home.join("config.toml"),
            schema: agent_schema(),
            agent: tokio::sync::Mutex::default(),
            seen: Mutex::default(),
            shared_changed: watch::Sender::new(()),
            // The defaults, which a file broken from the start keeps.
            agent_state: watch::Sender::new(Arc::new(ConfigGetResponse {
                revision: agent_revision(&ConfigDocument::default()),
                values: agent_values(&ConfigDocument::default(), &Config::default()),
                errors: Vec::new(),
            })),
            agent_config: Mutex::new(None),
            concurrency,
            clients: Clients::new(rho_home),
        };
        store.refresh_agent_blocking();
        store
    }

    /// The config a turn reads, or a session opened only to read its file:
    /// the last one that loaded, after reading `config.toml` again if it
    /// changed.
    pub(super) async fn agent_config(&self) -> Result<Arc<Config>, ConfigUnloaded> {
        let read = self.touch_agent().await;
        if let Some(config) = self.config().clone() {
            return Ok(config);
        }
        read?;
        Err(self.unloaded(&self.agent_state.borrow().errors))
    }

    /// `output.max_output_bytes` of the last config that loaded.
    pub(super) fn max_output_bytes(&self) -> usize {
        self.config().as_ref().map_or_else(
            || Config::default().max_output_bytes,
            |config| config.max_output_bytes,
        )
    }

    /// `behavior.max_session_depth` of the last config that loaded.
    pub(super) fn max_session_depth(&self) -> u32 {
        self.config().as_ref().map_or_else(
            || Config::default().max_session_depth,
            |config| config.max_session_depth,
        )
    }

    /// The setting that trusts projects' hooks as last read, `None` while
    /// nobody chose, for what cannot wait for a read.
    pub(super) fn last_hooks_setting(&self) -> Option<bool> {
        self.config().as_ref()?.trust_project_hooks
    }

    /// The config a session opens to run with: `config.toml` as it is now,
    /// after reading it again if it changed. A file that does not load fails
    /// the open, naming each problem, rather than leave the session on the
    /// last good values, and so does one someone is still saving.
    pub(super) async fn config_to_open(&self) -> Result<Arc<Config>, ConfigUnloaded> {
        self.touch_agent().await?;
        let state = self.agent_state.borrow();
        match self.config().clone() {
            Some(config) if state.errors.is_empty() => Ok(config),
            _ => Err(self.unloaded(&state.errors)),
        }
    }

    /// `config.toml` as a person reads it: on Windows, without the verbatim
    /// prefix the daemon's canonical home carries.
    fn shown_path(&self) -> String {
        rho_other_agents::paths::without_verbatim_prefix(self.agent_path.clone())
            .display()
            .to_string()
    }

    fn unloaded(&self, errors: &[WireError]) -> ConfigUnloaded {
        let doc = self.seen().as_ref().and_then(|seen| seen.document().ok());
        if let Some(message) =
            doc.and_then(|doc| from_2x(self.shown_path(), Some(&self.agent_path), &doc))
        {
            return ConfigUnloaded::From2x(message);
        }
        ConfigUnloaded::Invalid {
            path: self.shown_path(),
            errors: listed(errors),
        }
    }

    /// The agent's `config.toml`.
    pub(super) fn agent_path(&self) -> &Path {
        &self.agent_path
    }

    pub(super) fn schema(&self) -> ConfigSchemaAnswer {
        self.schema.clone()
    }

    pub(super) async fn register(
        &self,
        params: ConfigRegisterParams,
    ) -> Result<ConfigRegisterResponse, RpcError> {
        self.clients.register(params).await?;
        Ok(ConfigRegisterResponse {})
    }

    /// The namespace's state, current as of this call, to forward.
    pub(super) async fn get(&self, params: ConfigGetParams) -> Result<ConfigWatch, RpcError> {
        match params.namespace {
            ConfigNamespace::Agent => {
                // One still being saved shows as it last loaded.
                let _ = self.touch_agent().await;
                Ok(ConfigWatch::new(self.agent_state.subscribe()))
            }
            ConfigNamespace::Client { name } => self.clients.get(&name).await,
            _ => Err(unknown_namespace()),
        }
    }

    pub(super) async fn set(&self, params: ConfigSetParams) -> Result<ConfigSetResponse, RpcError> {
        let ConfigSetParams {
            namespace,
            layer,
            revision,
            writer,
            changes,
        } = params;
        match layer {
            ConfigLayer::Global => {}
            _ => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "the daemon writes only the global layer",
                ))
            }
        }
        match namespace {
            ConfigNamespace::Agent => {}
            ConfigNamespace::Client { name } => {
                return self.clients.set(&name, &revision, writer, &changes).await;
            }
            _ => return Err(unknown_namespace()),
        }
        let mut file = self.agent_to_edit().await?;
        let path = &self.agent_path;
        // Locked before the revision check, so the file the client read is
        // the one changed.
        let mut edit = Edit::open(path)?;
        self.take_read(Contents::of(&edit.doc))
            .map_err(being_saved)?;
        let current = self.agent_state.borrow().revision.clone();
        let admitted = file.run.admit(current, &revision, writer)?;
        apply_agent_changes(&mut edit.doc, &changes).map_err(change_error)?;
        let revision = self.save_agent(&mut file, &mut edit)?;
        file.run.landed(admitted, revision.clone());
        Ok(ConfigSetResponse { revision })
    }

    /// Applies the typed `edit` to `config.toml` under the agent lock,
    /// writing only what it changed, and publishes the agent namespace's
    /// new state, as `rho/config/set` does for the settings it names.
    /// Returns the config the file now loads as. Like a table write, it
    /// leaves pending `rho/config/set` revisions good unless it moved a key
    /// a setting reads.
    pub(in crate::app::daemon_host) async fn edit_agent(
        &self,
        edit: impl FnOnce(&mut Config),
    ) -> Result<Arc<Config>, RpcError> {
        let mut file = self.agent_to_edit().await?;
        // Locked before the read, so the change lands on the file as it is.
        let mut opened = Edit::open(&self.agent_path)?;
        apply_config_edit(&mut opened.doc, edit).map_err(change_error)?;
        self.save_agent(&mut file, &mut opened)?;
        Ok(self
            .config()
            .clone()
            .expect("a saved config was just published"))
    }

    /// Saves a change to `config.toml`, under the agent lock `_file`, and
    /// publishes the agent namespace's new state, with what someone else
    /// saved meanwhile. The file stays locked until `edit` is dropped.
    ///
    /// Returns the revision of the settings `edit` meant to leave. When the
    /// other edit changed settings too, that is not the one in force, so the
    /// client's next change conflicts until it has read them.
    fn save_agent(
        &self,
        _file: &mut AgentFile,
        edit: &mut Edit,
    ) -> Result<ConfigRevision, RpcError> {
        let meant = agent_revision(&edit.doc);
        edit.write(check_loads)?;
        self.take_read(Contents::of(&edit.doc))
            .map_err(being_saved)?;
        Ok(meant)
    }

    /// A caller that waited for the lock while another read found the file
    /// still being saved takes that answer, so any number of them wait as
    /// long as one.
    async fn lock_agent(&self) -> Result<tokio::sync::MutexGuard<'_, AgentFile>, ConfigUnloaded> {
        let asked = Instant::now();
        let file = self.agent.lock().await;
        if file.saving_at.is_some_and(|saving_at| saving_at >= asked) {
            return Err(self.saving());
        }
        Ok(file)
    }

    /// Reads `config.toml` again if it changed. Only then does it take the
    /// agent lock: hundreds may ask at once, and would wait for each other.
    async fn touch_agent(&self) -> Result<(), ConfigUnloaded> {
        let now = Contents::read_unchanged(&self.agent_path);
        if now.is_some() && now == *self.seen() {
            return Ok(());
        }
        self.lock_touched().await.map(drop)
    }

    /// The raw document for settings pages, even when the config won't load.
    pub(in crate::app::daemon_host) async fn agent_document(
        &self,
    ) -> Result<ConfigDocument, RpcError> {
        let mut file = self.lock_agent().await.map_err(being_saved)?;
        self.read_agent(&mut file)
            .await
            .for_request(&self.agent_path)
    }

    async fn read_agent(&self, file: &mut AgentFile) -> Contents {
        let now = Contents::read_async(&self.agent_path).await;
        file.saving_at = (now == Contents::Saving).then(Instant::now);
        now
    }

    /// The agent lock, once `config.toml` was read again if it changed.
    async fn lock_touched(&self) -> Result<tokio::sync::MutexGuard<'_, AgentFile>, ConfigUnloaded> {
        let mut file = self.lock_agent().await?;
        self.take_read(self.read_agent(&mut file).await)?;
        Ok(file)
    }

    /// [`Self::lock_touched`], for an edit, which then finds the file settled.
    async fn agent_to_edit(&self) -> Result<tokio::sync::MutexGuard<'_, AgentFile>, RpcError> {
        self.lock_touched().await.map_err(being_saved)
    }

    /// Reads `config.toml` again if it changed, blocking the thread, under
    /// the agent lock. One still being saved is left to the next touch.
    fn refresh_agent_blocking(&self) {
        let _ = self.take_read(Contents::read(&self.agent_path));
    }

    /// Publishes `now`, what `config.toml` holds, unless it was last seen to
    /// hold that; under the agent lock. One still being saved publishes
    /// nothing and fails with [`ConfigUnloaded::Saving`], unless no config
    /// loaded yet: the defaults published until then must not pass for the
    /// file's.
    fn take_read(&self, now: Contents) -> Result<(), ConfigUnloaded> {
        if now == Contents::Saving {
            *self.seen() = None;
            if self.config().is_none() {
                self.publish_errors(vec![WireError {
                    key: None,
                    message: self.saving().to_string(),
                }]);
            }
            return Err(self.saving());
        }
        if self.seen().as_ref() == Some(&now) {
            return Ok(());
        }
        // Until `now` is published, a touch waits for the agent lock.
        *self.seen() = None;
        tracing::debug!(target: "rho_coding_agent::app::daemon_host::settings", path = %self.agent_path.display(), "config file changed; loading it");
        match load_agent(&self.agent_path, &now) {
            Ok((doc, config)) => {
                self.publish_loaded(&doc, config);
            }
            Err(errors) => self.publish_broken(errors),
        }
        *self.seen() = Some(now);
        Ok(())
    }

    fn saving(&self) -> ConfigUnloaded {
        ConfigUnloaded::Saving {
            path: self.shown_path(),
        }
    }

    /// Publishes `config`, which `doc` loads as, with the settings it holds.
    /// Returns the revision now in force.
    fn publish_loaded(&self, doc: &ConfigDocument, config: Config) -> ConfigRevision {
        let state = ConfigGetResponse {
            revision: agent_revision(doc),
            values: agent_values(doc, &config),
            errors: Vec::new(),
        };
        self.concurrency.set_total(config.agent_concurrency);
        *self.config() = Some(Arc::new(config));
        let revision = state.revision.clone();
        self.publish(state);
        revision
    }

    /// Publishes the errors that keep `config.toml` from loading, keeping
    /// the last good values and revision.
    fn publish_broken(&self, errors: Vec<WireError>) {
        // Logged once per broken edit: only a changed file is read again.
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::settings",
            path = %self.shown_path(),
            errors = %listed(&errors),
            "config does not load; new sessions fail to open until it is fixed"
        );
        self.publish_errors(errors);
    }

    fn publish_errors(&self, errors: Vec<WireError>) {
        let state = ConfigGetResponse {
            errors,
            ..(**self.agent_state.borrow()).clone()
        };
        self.publish(state);
    }

    fn publish(&self, state: ConfigGetResponse) {
        if self.agent_state.send_if_modified(|current| {
            let changed = **current != state;
            if changed {
                *current = Arc::new(state);
            }
            changed
        }) {
            self.shared_changed.send_replace(());
        }
    }

    fn seen(&self) -> MutexGuard<'_, Option<Contents>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nothing panics while holding the lock, so a poisoned one is still
    /// consistent.
    fn config(&self) -> MutexGuard<'_, Option<Arc<Config>>> {
        self.agent_config
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The document `contents` of the file at `path` holds and the config it
/// loads as, or every error that keeps it from loading.
fn load_agent(
    path: &Path,
    contents: &Contents,
) -> Result<(ConfigDocument, Config), Vec<WireError>> {
    let doc = contents.document().map_err(|error| {
        vec![WireError {
            key: None,
            message: error.message(path),
        }]
    })?;
    let (config, warnings) = resolve_document(&doc).map_err(|errors| wire_errors(&errors))?;
    log_warnings(path, &warnings);
    Ok((doc, config))
}

/// An edit refused as the file is still being saved, which the client can
/// retry.
fn being_saved(saving: ConfigUnloaded) -> RpcError {
    RpcError::new(ErrorCode::ConfigConflict, saving.to_string())
}

/// Every error of a read, one per line, by setting when it has one.
fn listed(errors: &[WireError]) -> String {
    errors
        .iter()
        .map(|error| match &error.key {
            Some(key) => format!("`{key}`: {}", error.message),
            None => error.message.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn log_warnings(path: &Path, warnings: &[rho_sessions::config::ConfigWarning]) {
    for warning in warnings {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::settings", path = %path.display(), "{}", warning.message());
    }
}

pub(super) fn wire_errors(errors: &[ConfigError]) -> Vec<WireError> {
    errors
        .iter()
        .map(|error| WireError {
            key: error.key.as_deref().map(SettingKey::new),
            message: error.message.clone(),
        })
        .collect()
}

/// A change the daemon refused, naming each problem; nothing was written.
fn refused(errors: Vec<ConfigError>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, joined(&errors))
}

/// Why changes to `config.toml` were not written, for the client.
fn change_error(error: ChangeError) -> RpcError {
    match error {
        ChangeError::Refused(errors) => refused(errors),
        ChangeError::FileInvalid(errors) => {
            RpcError::new(ErrorCode::ConfigInvalid, joined(&errors))
        }
    }
}

/// Every error, one per line.
fn joined(errors: &[ConfigError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn unknown_namespace() -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, "unknown settings namespace")
}

#[cfg(test)]
#[path = "saving_tests.rs"]
mod saving_tests;

#[cfg(test)]
#[path = "outside_edits_tests.rs"]
mod outside_edits_tests;
