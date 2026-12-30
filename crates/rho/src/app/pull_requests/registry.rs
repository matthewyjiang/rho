//! Which forge serves a host: [`ForgeRegistry`], the daemon's one answer,
//! which reading, acting on and listing pull requests all ask.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Arc, Mutex, PoisonError},
};

use futures_util::future::BoxFuture;
use rho_protocol::methods::ForgeSource;

use super::{
    adapter::ExternalForge,
    cli_forge::{CliForge, Site},
    forge::Forge,
    gh::{GhCli, ReadError},
    gitlab::{GitLabForge, GITLAB},
    model::GITHUB,
};
use crate::config::{ForgeConfig, ForgeHost, ForgeProgram, ForgesConfig};
use rho_host_process::user_login::UserLogin;

/// Reads `[forges]` as `config.toml` has it now, or as it last had it while
/// the file does not load.
pub(crate) type ReadForges = Box<dyn Fn() -> BoxFuture<'static, ForgesConfig> + Send + Sync>;

/// The forge that serves each host, by one rule ([`Self::serving`]). Hosts
/// are in lowercase, as [`super::model::RepoId`] holds them.
///
/// Built-in hosts and the hosts with an entry in `[forges]` are trusted: a pull
/// request on one may be named from any workspace, and a branch whose
/// `origin` is on one is looked up. Only the user's config adds entries,
/// never an agent, because a forge sends the host it reads the user's
/// sign-in for it.
pub(crate) struct ForgeRegistry {
    /// The built-in `gh`, for every host without an entry that it serves.
    gh: Arc<dyn Forge>,
    /// Providers trusted without configuration, shared by reads and machine calls.
    builtins: BTreeMap<&'static str, Arc<dyn Forge>>,
    /// Gives an adapter its environment.
    login: Arc<UserLogin>,
    /// Asked before every answer, so an edit applies at once.
    config: Option<ReadForges>,
    /// The entries, as last read: each keeps where its program was found.
    entries: Mutex<Arc<Entries>>,
}

/// `[forges]`, and the forge of each entry.
#[derive(Default)]
struct Entries {
    config: ForgesConfig,
    by_host: BTreeMap<String, Arc<dyn Forge>>,
}

/// The forge that serves one host.
pub(crate) struct Served {
    pub(crate) host: String,
    pub(crate) source: ForgeSource,
    pub(crate) forge: Arc<dyn Forge>,
}

impl ForgeRegistry {
    /// The daemon's registry, with no entries until it is
    /// [`Self::following`] the config. Its adapters run with what `login`
    /// gives.
    pub(crate) fn for_daemon(login: Arc<UserLogin>) -> Self {
        Self::new(Arc::new(GhCli::for_daemon(ForgeProgram::gh())), login)
    }

    #[cfg(test)]
    pub(super) fn built_in(gh: Arc<dyn Forge>) -> Self {
        Self::new(
            gh,
            Arc::new(UserLogin::new(
                /*login*/ None,
                crate::caller_context::SESSION_NAMES,
            )),
        )
    }

    fn new(gh: Arc<dyn Forge>, login: Arc<UserLogin>) -> Self {
        let mut builtins = BTreeMap::from([
            (GITHUB, Arc::clone(&gh)),
            (
                GITLAB,
                Arc::new(GitLabForge(Arc::clone(&login))) as Arc<dyn Forge>,
            ),
        ]);
        for site in [Site::GitCafe, Site::Gitea, Site::Codeberg] {
            builtins.insert(site.host(), Arc::new(CliForge(site, Arc::clone(&login))));
        }
        Self {
            gh,
            builtins,
            login,
            config: None,
            entries: Mutex::default(),
        }
    }

    /// The user's login, whose environment its adapters run with.
    pub(crate) fn login(&self) -> &Arc<UserLogin> {
        &self.login
    }

    /// This registry, with the entries `config` reads.
    pub(crate) fn following(self, config: ReadForges) -> Self {
        Self {
            config: Some(config),
            ..self
        }
    }

    /// This registry with the entries the config has now, for one search that
    /// asks of many repositories: each answer of `self` reads the config.
    pub(crate) async fn as_of_now(&self) -> Self {
        Self {
            gh: Arc::clone(&self.gh),
            builtins: self.builtins.clone(),
            login: Arc::clone(&self.login),
            config: None,
            entries: Mutex::new(self.entries().await),
        }
    }

    /// The forge that serves `host`, in lowercase:
    ///
    /// 1. its entry's;
    /// 2. the built-in provider for github.com or gitlab.com;
    /// 3. for any other host, the built-in `gh` while `signed_in` says it
    ///    holds a sign-in for it. A caller asks the `gh` it would run, with
    ///    the environment it would run it in;
    /// 4. otherwise none.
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
        let (source, forge) = match entries.by_host.get(host) {
            Some(forge) => (ForgeSource::Config, forge),
            None => (ForgeSource::BuiltIn, self.builtins.get(host)?),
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

    /// The adapter that serves `host`, if its entry has one.
    pub(crate) async fn adapter(&self, host: &str) -> Option<Arc<ExternalForge>> {
        self.entries().await.by_host.get(host)?.clone().adapter()
    }

    /// Each host's adapter, by host.
    pub(crate) async fn adapters(&self) -> Vec<(String, Arc<ExternalForge>)> {
        let entries = self.entries().await;
        entries
            .by_host
            .iter()
            .filter_map(|(host, forge)| Some((host.clone(), forge.clone().adapter()?)))
            .collect()
    }

    /// Whether `host` is trusted.
    pub(super) async fn trusts(&self, host: &str) -> bool {
        self.trusted_host(host).await.is_some()
    }

    /// The forges of the trusted hosts: built-ins, then those with an
    /// entry, in order.
    pub(crate) async fn trusted(&self) -> Vec<Served> {
        let entries = self.entries().await;
        let others = entries.by_host.keys().map(String::as_str);
        self.builtins
            .keys()
            .copied()
            .chain(others.filter(|host| !self.builtins.contains_key(host)))
            .filter_map(|host| self.trusted_among(&entries, host))
            .collect()
    }

    /// The entries as the config has them now.
    async fn entries(&self) -> Arc<Entries> {
        let config = match &self.config {
            Some(read) => Some(read().await),
            None => None,
        };
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(config) = config.filter(|config| *config != entries.config) {
            *entries = Arc::new(entries.edited(config, &self.login));
        }
        Arc::clone(&entries)
    }

    /// This registry with an entry of `host` that `forge` reads.
    #[cfg(test)]
    fn with(self, host: &str, forge: Arc<dyn Forge>) -> Self {
        let entries = Entries {
            by_host: BTreeMap::from([(host.to_owned(), forge)]),
            ..Entries::default()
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
                            ExternalForge::new(host.to_owned(), adapter, Arc::clone(login));
                        if let Some(before) =
                            self.by_host.get(host).and_then(|old| old.clone().adapter())
                        {
                            forge = forge.replacing(&before);
                        }
                        Arc::new(forge)
                    }
                };
                (host.to_owned(), entry)
            })
            .collect();
        Self { config, by_host }
    }
}

/// Why nothing can be done on `host`, which no forge serves, for people.
pub(crate) fn no_forge(host: &str) -> String {
    format!(
        "Nothing on this machine serves pull requests on {host}. If it is a GitHub Enterprise host, sign gh in to it with `gh auth login --hostname {host}`. For any other forge, add an adapter for it to [forges] in config.toml."
    )
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
