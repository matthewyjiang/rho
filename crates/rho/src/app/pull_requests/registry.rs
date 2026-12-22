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
    gh::{Forge, GhCli, ReadError},
    model::GITHUB,
};
use crate::config::{ForgeHost, ForgeProgram, ForgesConfig};

/// Reads `[forges]` as `config.toml` has it now, or as it last had it while
/// the file does not load.
pub(crate) type ReadForges = Box<dyn Fn() -> BoxFuture<'static, ForgesConfig> + Send + Sync>;

/// The forge that serves each host, by one rule ([`Self::serving`]). Hosts
/// are in lowercase, as [`super::model::RepoId`] holds them.
///
/// github.com and the hosts with an entry in `[forges]` are trusted: a pull
/// request on one may be named from any workspace, and a branch whose
/// `origin` is on one is looked up. Only the user's config adds entries,
/// never an agent, because a forge sends the host it reads the user's
/// sign-in for it.
pub(crate) struct ForgeRegistry {
    /// The built-in `gh`, for every host without an entry that it serves.
    gh: Arc<dyn Forge>,
    /// Asked before every answer, so an edit applies at once.
    config: Option<ReadForges>,
    /// The entries, as last read: each keeps where its program was found.
    entries: Mutex<Arc<Entries>>,
}

/// `[forges]`, and the forge of each entry.
#[derive(Default)]
struct Entries {
    config: ForgesConfig,
    by_host: BTreeMap<String, Entry>,
}

#[derive(Clone)]
struct Entry {
    program: ForgeProgram,
    forge: Arc<dyn Forge>,
}

/// The forge that serves one host.
pub(crate) struct Served {
    pub(crate) host: String,
    pub(crate) source: ForgeSource,
    /// What it runs.
    pub(crate) program: ForgeProgram,
    /// Reads through it, in the daemon's own environment.
    pub(super) forge: Arc<dyn Forge>,
}

impl ForgeRegistry {
    /// The daemon's registry, with no entries until it is
    /// [`Self::following`] the config.
    pub(crate) fn for_daemon() -> Self {
        Self::built_in(Arc::new(GhCli::for_daemon(ForgeProgram::gh())))
    }

    /// The built-in `gh` alone.
    pub(super) fn built_in(gh: Arc<dyn Forge>) -> Self {
        Self {
            gh,
            config: None,
            entries: Mutex::default(),
        }
    }

    /// This registry, with the entries `config` reads.
    pub(crate) fn following(self, config: ReadForges) -> Self {
        Self {
            config: Some(config),
            ..self
        }
    }

    /// The forge that serves `host`, in lowercase:
    ///
    /// 1. its entry's;
    /// 2. for github.com, the built-in `gh`;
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
        Ok(signed_in.then(|| self.built_in_for(host, ForgeSource::SignedIn)))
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
        if let Some(entry) = entries.by_host.get(host) {
            let Entry { program, forge } = entry.clone();
            return Some(Served {
                host: host.to_owned(),
                source: ForgeSource::Config,
                program,
                forge,
            });
        }
        (host == GITHUB).then(|| self.built_in_for(host, ForgeSource::BuiltIn))
    }

    fn built_in_for(&self, host: &str, source: ForgeSource) -> Served {
        Served {
            host: host.to_owned(),
            source,
            program: ForgeProgram::gh(),
            forge: Arc::clone(&self.gh),
        }
    }

    /// Whether `host` is trusted.
    pub(super) async fn trusts(&self, host: &str) -> bool {
        let entries = self.entries().await;
        self.trusted_among(&entries, host).is_some()
    }

    /// The forges of the trusted hosts: github.com, then those with an
    /// entry, in order.
    pub(crate) async fn trusted(&self) -> Vec<Served> {
        let entries = self.entries().await;
        let others = entries.by_host.keys().map(String::as_str);
        std::iter::once(GITHUB)
            .chain(others.filter(|host| *host != GITHUB))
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
            *entries = Arc::new(Entries::of(config));
        }
        Arc::clone(&entries)
    }

    /// This registry with an entry of `host` that `forge` reads.
    #[cfg(test)]
    fn with(self, host: &str, forge: Arc<dyn Forge>) -> Self {
        let entry = Entry {
            program: ForgeProgram::gh(),
            forge,
        };
        let entries = Entries {
            by_host: BTreeMap::from([(host.to_owned(), entry)]),
            ..Entries::default()
        };
        Self {
            entries: Mutex::new(Arc::new(entries)),
            ..self
        }
    }
}

impl Entries {
    fn of(config: ForgesConfig) -> Self {
        let by_host = config
            .iter()
            .map(|(host, entry)| {
                let program = entry.gh.clone();
                let forge = Arc::new(GhCli::for_daemon(program.clone()));
                (host.to_owned(), Entry { program, forge })
            })
            .collect();
        Self { config, by_host }
    }
}

/// Why nothing can be done on `host`, which no forge serves, for people.
pub(crate) fn no_forge(host: &str) -> String {
    format!(
        "Nothing on this machine serves pull requests on {host}. If it is a GitHub Enterprise host, sign gh in to it with `gh auth login --hostname {host}`, or add it to [forges] in config.toml."
    )
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
