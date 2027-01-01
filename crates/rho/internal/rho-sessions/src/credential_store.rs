use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use rho_providers::credentials::{
    load_web_search_api_key, probe_credential_store, save_web_search_api_key, CredentialError,
    CredentialResult, CredentialStore, CredentialStoreBackend, CredentialStoreProbe,
    OsCredentialStore, WebSearchCredential,
};

use crate::config::{AuthOrigin, Config, ConversationModel, ProviderConfigs};
use rho_other_agents::ambient::Ambient;

mod client;

pub mod renewals;
mod selection;
mod startup_notice;
pub mod under_way;
pub mod wire;
pub(crate) use client::ClientCredentialStore;

pub use selection::{parse_environment, SelectedBy, StoreSelection};
pub use startup_notice::{notifying_store, StartupKeyringNotice};

/// The credentials of whoever this environment belongs to: this
/// process's own, or a daemon client's, which never include a variable
/// or a store choice of the daemon's (see [`ClientCredentialStore`]).
pub fn credentials(ambient: &Ambient) -> Arc<dyn CredentialStore> {
    match ambient {
        Ambient::ThisProcess => Arc::new(AppCredentialStore),
        Ambient::Client(variables) => Arc::new(ClientCredentialStore::new(Arc::clone(variables))),
    }
}

/// [`credentials`] for secrets no provider reads, such as an MCP
/// server's OAuth tokens, whose writes rebuild no session's provider.
pub fn untracked_credentials(ambient: &Ambient) -> Arc<dyn CredentialStore> {
    match ambient {
        Ambient::ThisProcess => Arc::new(UntrackedCredentialStore),
        Ambient::Client(variables) => {
            Arc::new(ClientCredentialStore::new(Arc::clone(variables)).untracked())
        }
    }
}

const LEGACY_POLICY_FILE: &str = "credential-store";
/// The variable that chooses a process's credential store over config.
pub const ENV_BACKEND: &str = "RHO_CREDENTIAL_STORE";

/// Application credential adapter selected by the configured backend.
///
/// Backend resolution order:
/// 1. `RHO_CREDENTIAL_STORE` for the current process
/// 2. `behavior.credential_store` in config.toml
/// 3. the legacy policy file, until a start saved its choice to config
/// 4. OS store (default when unset)
///
/// File storage must be chosen explicitly through `/login`, the CLI, config, or env.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppCredentialStore;

#[derive(Clone, Debug)]
pub struct StoreChoiceRequest {
    pub os: CredentialStoreProbe,
    pub file: CredentialStoreProbe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreChoiceOption {
    pub backend: CredentialStoreBackend,
    pub available: bool,
}

impl StoreChoiceRequest {
    pub fn probe() -> Self {
        Self {
            os: probe(CredentialStoreBackend::Os),
            file: probe(CredentialStoreBackend::File),
        }
    }

    pub fn options(&self) -> [StoreChoiceOption; 2] {
        [
            StoreChoiceOption {
                backend: CredentialStoreBackend::Os,
                available: self.os.available,
            },
            StoreChoiceOption {
                backend: CredentialStoreBackend::File,
                available: self.file.available,
            },
        ]
    }

    pub fn detail_for(&self, backend: CredentialStoreBackend) -> &str {
        match backend {
            CredentialStoreBackend::Os => self.os.detail.as_str(),
            CredentialStoreBackend::File => self.file.detail.as_str(),
        }
    }
}

/// How many times this process changed the credentials providers build
/// with (#1662). Providers capture their key or tokens when built, so a
/// session compares the [`CredentialGeneration`] its provider read at with
/// the current one before each prompt, and rebuilds the provider once it
/// moved: a key saved or a logout made by any client of the process (another
/// ACP request, a daemon client) applies to every running session from its
/// next prompt.
///
/// One generation covers every provider auth profile, so any provider
/// credential save, logout, or OAuth refresh makes every session in the
/// process rebuild its provider at its next prompt, never mid-turn. A
/// rebuild drops provider state such as a Codex continuation, so secrets no
/// provider reads, such as MCP servers' OAuth tokens and web-search keys, go
/// through [`UntrackedCredentialStore`] and leave it alone.
///
/// It moves after every write through [`AppCredentialStore`] that may have
/// changed something, and through [`AppCredentialStore::note_changed`] for
/// login state kept outside the store. Switching to another backend does
/// not move it: providers keep what they already hold, the write that
/// follows a switch moves it, and a session whose credentials are refused
/// rereads them anyway. OAuth refreshes save rotated tokens through the
/// store too, so a refresh in one session moves it and the others pick up
/// the rotated tokens on their next prompt instead of presenting the
/// replaced ones.
/// Writes by other processes do not move it;
/// [`AppCredentialStore::reread_external_logins`] covers those once a
/// provider refuses what it holds.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// A reading of the process's credential generation (see [`GENERATION`]),
/// taken before a provider reads credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CredentialGeneration(u64);

impl AppCredentialStore {
    /// Makes the next reads see logins saved by another process, such as a
    /// terminal login an editor ran. The OS store caches reads, including
    /// misses, for the life of the process; the file store always rereads.
    pub fn reread_external_logins() {
        OsCredentialStore::forget_cached_secrets();
    }

    /// The current credential generation. Take it before the build reads
    /// credentials, so a change that lands during the build still reads as
    /// after it.
    pub(crate) fn generation() -> CredentialGeneration {
        CredentialGeneration(GENERATION.load(Ordering::Acquire))
    }

    /// Records a change to what providers build with that is kept outside
    /// the credential store, such as an endpoint login recorded in config
    /// (see `app::endpoint_login`). Call once the change is written.
    pub fn note_changed() {
        GENERATION.fetch_add(1, Ordering::Release);
    }
}

pub type RenewalGate = (
    Arc<tokio::sync::Mutex<()>>,
    Option<Arc<dyn CredentialStore>>,
);

fn pin_store(store: Arc<dyn CredentialStore>, account: &str) -> CredentialResult<RenewalGate> {
    let (gate, pinned) = store.renewal_gate(account)?;
    Ok((gate, Some(pinned.unwrap_or(store))))
}

/// Keep tracking provider changes after resolving the process's backend.
struct Tracked(Arc<dyn CredentialStore>);

impl CredentialStore for Tracked {
    fn environment_variable(&self, name: &str) -> Option<String> {
        self.0.environment_variable(name)
    }
    fn environment(&self) -> Option<Vec<(String, String)>> {
        self.0.environment()
    }

    fn renewal_gate(&self, account: &str) -> CredentialResult<RenewalGate> {
        let (gate, pinned) = self.0.renewal_gate(account)?;
        Ok((
            gate,
            pinned.map(|store| Arc::new(Self(store)) as Arc<dyn CredentialStore>),
        ))
    }

    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.0.get_secret(account)
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        self.0.get_secret_fresh(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        tracked_set(self.0.as_ref(), account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        tracked_delete(self.0.as_ref(), account)
    }
}

impl CredentialStore for AppCredentialStore {
    fn renewal_gate(&self, account: &str) -> CredentialResult<RenewalGate> {
        pin_store(Arc::new(Tracked(selected_store()?)), account)
    }

    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        selected_store()?.get_secret(account)
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        selected_store()?.get_secret_fresh(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        tracked_set(selected_store()?.as_ref(), account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        tracked_delete(selected_store()?.as_ref(), account)
    }
}

/// Saves `secret` in `store` and moves the credential generation.
fn tracked_set(store: &dyn CredentialStore, account: &str, secret: &str) -> CredentialResult<()> {
    let saved = store.set_secret(account, secret);
    // A failed write may still have changed the store, as an OS store
    // that wrote part of an entry does, so every attempt counts.
    AppCredentialStore::note_changed();
    saved
}

/// Deletes `account` from `store` and moves the credential generation when
/// that may have changed something.
fn tracked_delete(store: &dyn CredentialStore, account: &str) -> CredentialResult<bool> {
    let deleted = store.delete_secret(account);
    // Deleting nothing changed nothing a provider could have read; a
    // failed delete may have removed part of an entry.
    if !matches!(deleted, Ok(false)) {
        AppCredentialStore::note_changed();
    }
    deleted
}

/// The credential store [`AppCredentialStore`] reads and writes, for secrets
/// no model provider reads, such as MCP servers' OAuth tokens and web-search
/// keys. Its writes leave the credential generation (see [`GENERATION`])
/// alone, so they rebuild no session's provider. The caller decides that
/// what it writes feeds no provider.
#[derive(Clone, Copy, Debug, Default)]
pub struct UntrackedCredentialStore;

impl CredentialStore for UntrackedCredentialStore {
    fn renewal_gate(&self, account: &str) -> CredentialResult<RenewalGate> {
        pin_store(selected_store()?, account)
    }

    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        selected_store()?.get_secret(account)
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        selected_store()?.get_secret_fresh(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        selected_store()?.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        selected_store()?.delete_secret(account)
    }
}

pub fn probe(backend: CredentialStoreBackend) -> CredentialStoreProbe {
    probe_credential_store(backend)
}

/// The store a daemon started from this process keeps secrets in: the one
/// the default config saves, without this process's `RHO_CREDENTIAL_STORE`,
/// which such a daemon does not inherit (#1779). Opened at each access, so a
/// default config that does not load fails only the reads that need it.
#[derive(Clone, Copy, Debug, Default)]
pub struct DaemonCredentialStore;

impl DaemonCredentialStore {
    fn store(self) -> CredentialResult<Arc<dyn CredentialStore>> {
        let saved = saved_policy_backend(None).map_err(|error| {
            CredentialError::StoreUnavailable(format!("the daemon's config: {error:#}"))
        })?;
        under_way::open(StoreSelection::resolve(None, saved).backend)
    }
}

impl CredentialStore for DaemonCredentialStore {
    fn renewal_gate(&self, account: &str) -> CredentialResult<RenewalGate> {
        pin_store(self.store()?, account)
    }

    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.store()?.get_secret(account)
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        self.store()?.get_secret_fresh(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.store()?.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.store()?.delete_secret(account)
    }
}

/// Backend saved in config, ignoring env overrides.
///
/// `None` means the setting is unset and the OS store is used by default.
/// Reads are non-destructive: legacy policy files are not removed here.
pub fn saved_policy_backend(
    config_path: Option<&Path>,
) -> anyhow::Result<Option<CredentialStoreBackend>> {
    let path = match config_path {
        Some(path) => path.to_path_buf(),
        None => Config::default_path()?,
    };
    Ok(chosen_backend(Config::load(Some(path))?.credential_store)?)
}

/// The backend `config` chooses, else the legacy policy file, which stays
/// until a start could save its choice to config.
pub fn chosen_backend(
    config: Option<CredentialStoreBackend>,
) -> CredentialResult<Option<CredentialStoreBackend>> {
    match config {
        Some(backend) => Ok(Some(backend)),
        None => read_legacy_policy_file(),
    }
}

/// Saves the web-search keys a 2.x config held in plaintext, keeping any
/// key already stored, and returns the credentials whose stored key
/// differs and was kept. Writes to the store `config_backend` (the upgraded
/// file's, else the legacy policy file's) and the environment select,
/// opened for this call only: startup opens the process's store later.
pub fn save_migrated_web_search_keys(
    config_backend: Option<CredentialStoreBackend>,
    keys: &[(WebSearchCredential, String)],
) -> anyhow::Result<Vec<WebSearchCredential>> {
    let store = under_way::open(resolve_backend(chosen_backend(config_backend)?)?)?;
    let mut kept = Vec::new();
    for (credential, key) in keys {
        match load_web_search_api_key(store.as_ref(), *credential)? {
            None => save_web_search_api_key(store.as_ref(), *credential, key)?,
            Some(stored) if stored == *key => {}
            Some(_) => kept.push(*credential),
        }
    }
    Ok(kept)
}

/// Why [`set_backend`] did not switch stores.
#[derive(Debug, thiserror::Error)]
pub enum SetBackendError {
    /// The store did not take a temporary secret; why, from the probe.
    #[error("{0}")]
    Unavailable(String),
    /// Config could not be saved, or the store could not be opened.
    #[error("{0:#}")]
    Save(anyhow::Error),
}

/// Persist the backend in config.toml and open it for this process, once
/// it took a temporary secret.
pub fn set_backend(
    backend: CredentialStoreBackend,
    config_path: Option<PathBuf>,
) -> Result<PathBuf, SetBackendError> {
    let availability = probe(backend);
    if !availability.available {
        return Err(SetBackendError::Unavailable(availability.detail));
    }
    save_backend(backend, config_path).map_err(SetBackendError::Save)
}

fn save_backend(
    backend: CredentialStoreBackend,
    config_path: Option<PathBuf>,
) -> anyhow::Result<PathBuf> {
    let path = match config_path {
        Some(path) => path,
        None => Config::default_path()?,
    };
    Config::edit(&path, |config| config.credential_store = Some(backend))?;
    activate_saved_backend(backend, &path)?;
    Ok(path)
}

/// Open a choice already saved by the local setter or the daemon's settings
/// store. An error here does not undo the saved choice.
pub fn activate_saved_backend(backend: CredentialStoreBackend, path: &Path) -> anyhow::Result<()> {
    remember_config_path(path);
    activate(backend)?;
    retire_legacy_policy(path);
    Ok(())
}

/// Resolve and open the backend once for this process from config + env,
/// and say which it opened.
///
/// Also absorbs the legacy policy file and promotes a keyless custom host
/// whose key is stored, saving only those keys. When they cannot be saved, it
/// warns, only this process has the promotion, and the next start tries again.
/// Call at startup, not on every settings read.
pub fn initialize_from_config(
    config: &mut Config,
    config_path: &Path,
) -> anyhow::Result<CredentialStoreBackend> {
    remember_config_path(config_path);
    let chosen = chosen_backend(config.credential_store)?;
    let absorbed = chosen != config.credential_store;
    config.credential_store = chosen;
    let resolved = resolve_backend(chosen)?;
    activate(resolved)?;
    let promoted = config.promote_stored_custom_auth(&AppCredentialStore);
    if absorbed || promoted {
        let promoted = promoted
            .then(|| config.conversation_model.clone())
            .flatten();
        let saved = Config::edit(config_path, |saved| {
            saved.credential_store = saved.credential_store.or(chosen);
            // A CLI override may have picked another provider; promote only
            // the saved one.
            if let (Some(promoted), Some(saved)) = (promoted, saved.conversation_model.as_mut()) {
                if saved.provider == promoted.provider {
                    saved.choose_auth(promoted.auth);
                }
            }
        });
        if let Err(error) = saved {
            let warning = format!(
                "could not save the credential store choice or sign-in method to config; the next start tries again: {error:#}"
            );
            // A daemon's stderr may go nowhere, so log it too; under journald it
            // shows twice.
            tracing::warn!(target: "rho_coding_agent::credential_store", "{warning}");
            crate::stdio::warn(&warning);
            return Ok(resolved);
        }
    }
    retire_legacy_policy(config_path);
    Ok(resolved)
}

/// Opens the backend `config` selects inside a running process: for a
/// sign-in or sign-out (see `app::credential_writes`), and for a session the
/// daemon opens, whose config may have chosen another store since the daemon
/// started. Unlike [`initialize_from_config`] it runs no migrations and
/// writes nothing, so it is safe beside startup or a live session. A store
/// that cannot be opened closes the one open before, so reads fail with the
/// same error instead of going on in a store config no longer selects.
pub fn activate_from_config(config: &Config, config_path: &Path) -> anyhow::Result<()> {
    remember_config_path(config_path);
    let opened = chosen_backend(config.credential_store)
        .and_then(resolve_backend)
        .and_then(activate);
    if opened.is_err() {
        process_state()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .store = None;
    }
    Ok(opened?)
}

/// Build a choice request when login still needs an explicit backend
/// selection: nothing chose one. An unknown `RHO_CREDENTIAL_STORE` or legacy
/// policy counts as a choice, which the sign-in then refuses.
pub fn choice_request(config: &Config) -> Option<StoreChoiceRequest> {
    let selection = environment_backend().and_then(|environment| {
        Ok(StoreSelection::resolve(
            environment,
            chosen_backend(config.credential_store)?,
        ))
    });
    let unchosen = selection.is_ok_and(|selection| selection.selected_by == SelectedBy::Default);
    unchosen.then(StoreChoiceRequest::probe)
}

pub fn configured_backend() -> CredentialResult<CredentialStoreBackend> {
    backend_from(environment_backend()?, read_config_backend)
}

/// The store `environment` chooses, else the config `read` gives. A config
/// that does not load chooses the default one, but one still being saved
/// chooses none: the store opened here stays the process's.
fn backend_from(
    environment: Option<CredentialStoreBackend>,
    read: impl FnOnce() -> anyhow::Result<Option<CredentialStoreBackend>>,
) -> CredentialResult<CredentialStoreBackend> {
    if let Some(backend) = environment {
        return Ok(backend);
    }
    match read() {
        Err(error) if crate::settled_file::is_still_saving(&error) => {
            Err(CredentialError::StoreUnavailable(format!("{error:#}")))
        }
        read => Ok(StoreSelection::resolve(None, read.ok().flatten()).backend),
    }
}

/// `RHO_CREDENTIAL_STORE` in this process's environment, parsed; `None`
/// when it is unset or blank.
pub fn environment_backend() -> CredentialResult<Option<CredentialStoreBackend>> {
    selection::parse_environment(std::env::var(ENV_BACKEND).ok().as_deref())
}

/// The store this process selects with `environment`, its parsed
/// [`environment_backend`], and the config as it is on disk now. A config
/// that cannot be read, or is still being saved, selects nothing here: this
/// only reports, and opens no store for later.
pub fn current_selection(environment: Option<CredentialStoreBackend>) -> StoreSelection {
    StoreSelection::resolve(environment, read_config_backend().ok().flatten())
}

pub(crate) fn build_provider_from_config(
    config: &Config,
    credential_store: Arc<dyn CredentialStore>,
) -> Result<Arc<dyn rho_sdk::provider::ModelProvider>, rho_providers::model::ModelError> {
    let _scope = config
        .providers
        .thread_scope()
        .map_err(|error| rho_providers::model::ModelError::InvalidResponse(error.to_string()))?;
    let options = crate::sdk_config::provider_options_from_config(config)?;
    let credentials = rho_providers::auth::provider_credentials::ApplicationCredentialSource::new(
        credential_store,
    );
    rho_providers::providers::build_sdk_provider_with_source(options, &credentials)
}

/// Live rebuilds await catalog hydrate so npm-following providers pick the
/// advertised adapter before the first request, not after a background fetch.
///
/// Options are resolved synchronously so the thread-local custom-provider
/// overlay is never held across the catalog await.
pub(crate) async fn build_provider_from_config_ensuring_catalog(
    config: &Config,
    credential_store: Arc<dyn CredentialStore>,
) -> Result<Arc<dyn rho_sdk::provider::ModelProvider>, rho_providers::model::ModelError> {
    let options = crate::sdk_config::provider_options_from_config(config)?;
    options.ensure_catalog_for_construction().await;
    build_provider_from_config(config, credential_store)
}

/// A provider for `model` on the configured `providers`, so a configured
/// endpoint or custom provider reaches the model, signed in with
/// `credentials`: those of whoever the provider acts for, a session's own
/// inside one (see
/// [`crate::session_environment::SessionEnvironment::credentials`]).
pub async fn build_provider(
    providers: &ProviderConfigs,
    provider: &str,
    model: &str,
    reasoning: rho_providers::reasoning::ReasoningLevel,
    auth: &str,
    credentials: Arc<dyn CredentialStore>,
) -> Result<Arc<dyn rho_sdk::provider::ModelProvider>, rho_providers::model::ModelError> {
    let config = Config {
        conversation_model: Some(ConversationModel::new(
            provider,
            model,
            auth,
            AuthOrigin::Inferred,
        )),
        reasoning,
        providers: providers.clone(),
        ..Config::default()
    };
    build_provider_from_config_ensuring_catalog(&config, credentials).await
}

fn resolve_backend(
    config_backend: Option<CredentialStoreBackend>,
) -> CredentialResult<CredentialStoreBackend> {
    Ok(StoreSelection::resolve(environment_backend()?, config_backend).backend)
}

fn activate(backend: CredentialStoreBackend) -> CredentialResult<()> {
    let store = notifying_store(under_way::open(backend)?, backend);
    let mut guard = process_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard.store = Some(store);
    Ok(())
}

fn remember_config_path(path: &Path) {
    let mut guard = process_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard.config_path = Some(path.to_path_buf());
}

fn selected_store() -> CredentialResult<Arc<dyn CredentialStore>> {
    {
        let guard = process_state()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(store) = guard.store.as_ref() {
            return Ok(Arc::clone(store));
        }
    }
    let backend = configured_backend()?;
    activate(backend)?;
    let guard = process_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    guard.store.clone().ok_or_else(|| {
        CredentialError::StoreUnavailable("credential store failed to initialize".into())
    })
}

struct ProcessState {
    store: Option<Arc<dyn CredentialStore>>,
    config_path: Option<PathBuf>,
}

fn process_state() -> &'static Mutex<ProcessState> {
    static STATE: OnceLock<Mutex<ProcessState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(ProcessState {
            store: None,
            config_path: None,
        })
    })
}

fn read_config_backend() -> anyhow::Result<Option<CredentialStoreBackend>> {
    let path = process_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .config_path
        .clone();
    saved_policy_backend(path.as_deref())
}

fn read_legacy_policy_file() -> CredentialResult<Option<CredentialStoreBackend>> {
    let path = match legacy_policy_path() {
        Ok(path) => path,
        Err(_) => return Ok(None),
    };
    let value = match std::fs::read_to_string(&path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(CredentialError::StoreUnavailable(format!(
                "could not read legacy credential-store policy {}: {error}",
                path.display()
            )))
        }
    };
    Ok(Some(CredentialStoreBackend::parse(&value)?))
}

/// Removes the legacy policy file once `config_path` holds a choice, if that is
/// the default config, which the file belongs to. A file left behind loses to
/// that choice.
fn retire_legacy_policy(config_path: &Path) {
    // `RHO_HOME` may be relative, while a start makes its config's path absolute.
    let is_default = Config::default_path().is_ok_and(|default| {
        matches!(
            (std::path::absolute(default), std::path::absolute(config_path)),
            (Ok(default), Ok(used)) if default == used
        )
    });
    if !is_default {
        return;
    }
    let removed = legacy_policy_path().and_then(|path| match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    });
    if let Err(error) = removed {
        tracing::warn!(target: "rho_coding_agent::credential_store", error = %format!("{error:#}"), "could not remove the old credential-store policy");
    }
}

fn legacy_policy_path() -> anyhow::Result<PathBuf> {
    Ok(rho_other_agents::paths::rho_dir()?.join(LEGACY_POLICY_FILE))
}

#[cfg(test)]
#[path = "credential_store_tests.rs"]
mod tests;
