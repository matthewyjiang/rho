//! Which forge serves a host: [`ForgeRegistry`], the daemon's one answer,
//! which reading, acting on and listing pull requests all ask.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::{Arc, Mutex, PoisonError},
};

use futures_util::future::BoxFuture;
use rho_protocol::methods::ForgeSource;

use super::{
    forge::Forge,
    gh::{GhCli, ReadError},
    gitlab::{GitLabForge, GITLAB},
    model::GITHUB,
    script::{
        host::{built_in, HostScript, ScriptFile, ScriptOrigin},
        ScriptForge,
    },
};
use crate::forges::{ForgeConfig, ForgeHost, ForgeProgram, ForgesConfig};
use rho_host_process::user_login::UserLogin;

/// Reads `[forges]` as `config.toml` has it now, or as it last had it while
/// the file does not load.
pub type ReadForges = Box<dyn Fn() -> BoxFuture<'static, ForgesConfig> + Send + Sync>;

/// Reads the Git host scripts that are on now.
pub type ReadScripts = Box<dyn Fn() -> BoxFuture<'static, Vec<ScriptFile>> + Send + Sync>;

/// The forge that serves each host, by one rule (`Self::serving`). Hosts
/// are in lowercase, as `super::model::RepoId` holds them.
///
/// Built-in hosts and the hosts with an entry in `[forges]` are trusted: a pull
/// request on one may be named from any workspace, and a branch whose
/// `origin` is on one is looked up. Only the user's config and the extensions
/// they turned on add hosts, never an agent, because a forge sends the host it reads the user's
/// sign-in for it.
pub struct ForgeRegistry {
    /// The built-in `gh`, for every host without an entry that it serves.
    gh: Arc<dyn Forge>,
    /// Providers trusted without configuration, shared by reads and machine calls.
    builtins: BTreeMap<String, Arc<dyn Forge>>,
    /// Gives an adapter its environment.
    login: Arc<UserLogin>,
    /// Asked before every answer, so an edit applies at once.
    config: Option<ReadForges>,
    /// Asked too. The built-in scripts are on unless it says otherwise.
    scripts: ReadScripts,
    /// The entries, as last read: each keeps where its program was found.
    entries: Mutex<Arc<Entries>>,
}

/// `[forges]` and the scripts that are on, with the forge of each host.
struct Entries {
    config: ForgesConfig,
    by_host: BTreeMap<String, Arc<dyn Forge>>,
    scripts: Arc<Scripts>,
}

#[derive(Default)]
struct Scripts {
    files: Vec<ScriptFile>,
    by_host: BTreeMap<String, (ScriptOrigin, Arc<dyn Forge>)>,
}

/// The forge that serves one host.
pub struct Served {
    pub host: String,
    pub source: ForgeSource,
    pub(crate) forge: Arc<dyn Forge>,
}

impl ForgeRegistry {
    /// The daemon's registry, with no entries until it is
    /// [`Self::following`] the config. Its adapters run with what `login`
    /// gives.
    pub fn for_daemon(login: Arc<UserLogin>) -> Self {
        Self::new(Arc::new(GhCli::for_daemon(ForgeProgram::gh())), login)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn scripted(gh: Arc<super::ScriptedForge>, login: UserLogin) -> Self {
        Self::new(gh, Arc::new(login))
    }

    fn new(gh: Arc<dyn Forge>, login: Arc<UserLogin>) -> Self {
        let builtins = BTreeMap::from([
            (GITHUB.to_owned(), Arc::clone(&gh)),
            (
                GITLAB.to_owned(),
                Arc::new(GitLabForge(Arc::clone(&login))) as Arc<dyn Forge>,
            ),
        ]);
        // No script is loaded here: this may run on the main thread, whose
        // stack is 1 MiB on Windows. The first answer loads them.
        let entries = Entries {
            config: ForgesConfig::default(),
            by_host: BTreeMap::new(),
            scripts: Arc::default(),
        };
        Self {
            gh,
            builtins,
            login,
            config: None,
            scripts: always(built_in()),
            entries: Mutex::new(Arc::new(entries)),
        }
    }

    /// The user's login, whose environment its adapters run with.
    pub fn login(&self) -> &Arc<UserLogin> {
        &self.login
    }

    /// This registry, with the entries `config` reads.
    pub fn following(self, config: ReadForges) -> Self {
        Self {
            config: Some(config),
            ..self
        }
    }

    /// This registry, with the hosts of the scripts `scripts` reads.
    pub fn with_scripts(self, scripts: ReadScripts) -> Self {
        Self { scripts, ..self }
    }

    /// This registry with the entries the config has now, for one search that
    /// asks of many repositories: each answer of `self` reads the config.
    pub async fn as_of_now(&self) -> Self {
        let entries = self.entries().await;
        Self {
            gh: Arc::clone(&self.gh),
            builtins: self.builtins.clone(),
            login: Arc::clone(&self.login),
            config: None,
            scripts: always(entries.scripts.files.clone()),
            entries: Mutex::new(entries),
        }
    }

    /// The forge that serves `host`, in lowercase:
    ///
    /// 1. its entry's;
    /// 2. the script that connects it, the user's own before a built-in one;
    /// 3. the built-in provider for github.com or gitlab.com;
    /// 4. for any other host, the built-in `gh` while `signed_in` says it
    ///    holds a sign-in for it. A caller asks the `gh` it would run, with
    ///    the environment it would run it in;
    /// 5. otherwise none.
    ///
    /// # Errors
    ///
    /// `signed_in`'s, when it couldn't tell.
    pub(crate) async fn serving<Asked, E>(
        &self,
        host: &str,
        signed_in: impl FnOnce() -> Asked,
    ) -> Result<Option<Served>, E>
    where
        Asked: Future<Output = Result<bool, E>>,
    {
        let entries = self.entries().await;
        if let Some(trusted) = self.trusted_among(&entries, host) {
            return Ok(Some(trusted));
        }
        // `gh` takes an empty host as its default one.
        let named = ForgeHost::try_from(host.to_owned()).is_ok();
        let signed_in = named && signed_in().await?;
        Ok(signed_in.then(|| Served {
            host: host.to_owned(),
            source: ForgeSource::SignedIn,
            forge: Arc::clone(&self.gh),
        }))
    }

    /// The forge of `host` for a read, which the daemon makes in its own
    /// environment ([`Self::serving`]).
    pub(super) async fn reading(&self, host: &str) -> Result<Arc<dyn Forge>, ReadError> {
        match self.serving(host, || self.gh.signed_in(host)).await? {
            Some(served) => Ok(served.forge),
            None => Err(ReadError::NoForge(no_forge(host))),
        }
    }

    /// The forge of `host` if it is trusted, given `entries`.
    fn trusted_among(&self, entries: &Entries, host: &str) -> Option<Served> {
        let (source, forge) = if let Some(forge) = entries.by_host.get(host) {
            (ForgeSource::Config, forge)
        } else if let Some((origin, forge)) = entries.scripts.by_host.get(host) {
            let source = match origin {
                ScriptOrigin::BuiltIn => ForgeSource::BuiltIn,
                ScriptOrigin::Own => ForgeSource::Extension,
            };
            (source, forge)
        } else {
            (ForgeSource::BuiltIn, self.builtins.get(host)?)
        };
        Some(Served {
            host: host.to_owned(),
            source,
            forge: Arc::clone(forge),
        })
    }

    pub(super) async fn trusted_host(&self, host: &str) -> Option<Arc<dyn Forge>> {
        let entries = self.entries().await;
        self.trusted_among(&entries, host)
            .map(|served| served.forge)
    }

    /// The adapter that serves `host`, a program or a script, if one does.
    pub(crate) async fn script(&self, host: &str) -> Option<Arc<ScriptForge>> {
        self.trusted_host(host).await?.script()
    }

    /// Each host's adapter, by host.
    pub(crate) async fn scripts(&self) -> Vec<(String, Arc<ScriptForge>)> {
        self.trusted()
            .await
            .into_iter()
            .filter_map(|served| Some((served.host, served.forge.script()?)))
            .collect()
    }

    /// Whether `host` is trusted.
    pub(super) async fn trusts(&self, host: &str) -> bool {
        self.trusted_host(host).await.is_some()
    }

    /// The forges of the trusted hosts: built-ins and scripts, then those with
    /// an entry, in order.
    pub async fn trusted(&self) -> Vec<Served> {
        let entries = self.entries().await;
        let scripts = entries.scripts.by_host.keys();
        let first: BTreeSet<&String> = self.builtins.keys().chain(scripts).collect();
        let others = entries.by_host.keys();
        first
            .iter()
            .copied()
            .chain(others.filter(|host| !first.contains(host)))
            .filter_map(|host| self.trusted_among(&entries, host))
            .collect()
    }

    /// The entries as the config has them now.
    async fn entries(&self) -> Arc<Entries> {
        let config = match &self.config {
            Some(read) => Some(read().await),
            None => None,
        };
        let scripts = self.scripts_of((self.scripts)().await).await;
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(config) = config.filter(|config| *config != entries.config) {
            *entries = Arc::new(entries.edited(config, &self.login));
        }
        if let Some(scripts) = scripts {
            *entries = Arc::new(Entries {
                config: entries.config.clone(),
                by_host: entries.by_host.clone(),
                scripts,
            });
        }
        Arc::clone(&entries)
    }

    /// `files` ready to ask, unless they are the ones in use.
    async fn scripts_of(&self, files: Vec<ScriptFile>) -> Option<Arc<Scripts>> {
        {
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            if entries.scripts.files == files {
                return None;
            }
        }
        let login = Arc::clone(&self.login);
        // A file's own statements may take a moment, and need stack.
        tokio::task::spawn_blocking(move || Arc::new(Scripts::read(files, &login)))
            .await
            .inspect_err(|error| tracing::warn!(%error, "could not load Git host scripts"))
            .ok()
    }

    /// This registry with an entry of `host` that `forge` reads.
    #[cfg(test)]
    fn with(self, host: &str, forge: Arc<dyn Forge>) -> Self {
        let entries = Entries {
            config: ForgesConfig::default(),
            by_host: BTreeMap::from([(host.to_owned(), forge)]),
            scripts: Arc::default(),
        };
        Self {
            entries: Mutex::new(Arc::new(entries)),
            ..self
        }
    }
}

impl Entries {
    /// These, as `config` has them. An entry it doesn't change stays, with
    /// what its adapter last said it claims, which must outlast an edit of
    /// another while the adapter fails.
    fn edited(&self, config: ForgesConfig, login: &Arc<UserLogin>) -> Self {
        let by_host = config
            .iter()
            .map(|(host, entry)| {
                let mut before = self.config.iter();
                let same = before.any(|before| before == (host, entry));
                if let Some(kept) = self.by_host.get(host).filter(|_| same) {
                    return (host.to_owned(), kept.clone());
                }
                let entry: Arc<dyn Forge> = match entry.clone() {
                    ForgeConfig::Gh(program) => Arc::new(GhCli::for_daemon(program)),
                    ForgeConfig::Adapter(adapter) => {
                        let mut forge =
                            ScriptForge::new(host.to_owned(), adapter, Arc::clone(login));
                        if let Some(before) =
                            self.by_host.get(host).and_then(|old| old.clone().script())
                        {
                            forge = forge.replacing(&before);
                        }
                        Arc::new(forge)
                    }
                };
                (host.to_owned(), entry)
            })
            .collect();
        Self {
            config,
            by_host,
            scripts: Arc::clone(&self.scripts),
        }
    }
}

impl Scripts {
    fn read(files: Vec<ScriptFile>, login: &Arc<UserLogin>) -> Self {
        let mut by_host = BTreeMap::<String, (ScriptOrigin, Arc<dyn Forge>)>::new();
        for file in &files {
            // The extension list showed a wrong declaration before this.
            let hosts = HostScript::read(&file.name, &file.source)
                .inspect_err(|error| tracing::warn!(%error, file = file.name, "could not load"))
                .unwrap_or_default();
            for script in hosts {
                let host = script.host.clone();
                let own = matches!(by_host.get(&host), Some((ScriptOrigin::Own, _)));
                if !own {
                    let forge = ScriptForge::scripted(script, Arc::clone(login));
                    by_host.insert(host, (file.origin, Arc::new(forge)));
                }
            }
        }
        Self { files, by_host }
    }
}

/// Reads `files` each time.
fn always(files: Vec<ScriptFile>) -> ReadScripts {
    Box::new(move || Box::pin(std::future::ready(files.clone())))
}

/// Why nothing can be done on `host`, which no forge serves, for people.
pub(crate) fn no_forge(host: &str) -> String {
    format!(
        "Nothing on this machine serves pull requests on {host}. If it is a GitHub Enterprise host, sign gh in to it with `gh auth login --hostname {host}`. For any other forge, add or turn on an extension for it; see /extensions."
    )
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
