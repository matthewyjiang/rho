//! Which forge serves a host: [`ForgeRegistry`], the daemon's one answer,
//! which reading, acting on and listing pull requests all ask.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use futures_util::future::BoxFuture;
use rho_protocol::methods::ForgeSource;
use tokio::time::Instant;

use super::{
    forge::Forge,
    gh::{GhCli, ReadError},
    gitlab::{GitLabForge, GITLAB},
    model::GITHUB,
    script::{
        call::CallFailed,
        host::{HostScript, ScriptFile, ANY_HOST},
        ScriptForge,
    },
};
use crate::forges::ForgeHost;
use rho_host_process::user_login::UserLogin;

/// Reads the Git host scripts there are now. The first that names a host
/// serves it.
pub type ReadScripts = Box<dyn Fn() -> BoxFuture<'static, Vec<ScriptFile>> + Send + Sync>;

/// How long a program's word that it is signed in to a server counts, or that
/// it isn't. Asking takes 20 to 45 ms a program (tea 0.16, glab 1.141, gh
/// 2.99, 2027-01-01).
const SIGNED_IN_FOR: Duration = Duration::from_secs(60);

/// The forge that serves each host, by one rule (`Self::serving`). Hosts
/// are in lowercase, as `super::model::RepoId` holds them.
///
/// The hosts rho and the extensions that are on name are trusted: a pull
/// request on one may be named from any workspace, and a branch whose
/// `origin` is on one is looked up. Only the extensions the user turned on
/// add hosts, never an agent, because a forge sends the host it reads the
/// user's sign-in for it. A server that only a sign-in names is not trusted:
/// it is read when someone asks for a pull request of a workspace whose
/// `origin` is there.
pub struct ForgeRegistry {
    /// The built-in `gh`, for every host nothing else serves that it is
    /// signed in to.
    gh: Arc<dyn Forge>,
    /// Providers trusted without configuration, shared by reads and machine calls.
    builtins: BTreeMap<String, Arc<dyn Forge>>,
    /// Gives a script's programs their environment.
    login: Arc<UserLogin>,
    /// Asked before every answer, so turning one on or off applies at once.
    read_scripts: Option<ReadScripts>,
    /// The scripts, as last read.
    scripts: Mutex<Arc<Scripts>>,
}

/// The scripts that are on, with the forge of each host.
#[derive(Default)]
struct Scripts {
    files: Vec<ScriptFile>,
    by_host: BTreeMap<String, (ForgeSource, Arc<dyn Forge>)>,
    /// Those for every server their program is signed in to, the user's own
    /// first.
    for_signed_in: Vec<Arc<HostScript>>,
    signed_in: Mutex<BTreeMap<String, SignedIn>>,
}

/// What the programs last said of one server.
#[derive(Clone)]
struct SignedIn {
    at: Instant,
    /// The forge of the first that is signed in to it.
    forge: Option<Arc<dyn Forge>>,
}

/// The forge that serves one host.
pub struct Served {
    pub host: String,
    pub source: ForgeSource,
    pub(crate) forge: Arc<dyn Forge>,
}

impl ForgeRegistry {
    /// The daemon's registry, with no scripts until it has some
    /// ([`Self::with_scripts`]). Their programs run with what `login` gives.
    pub fn for_daemon(login: Arc<UserLogin>) -> Self {
        Self::new(Arc::new(GhCli::for_daemon()), login)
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
        Self {
            gh,
            builtins,
            login,
            read_scripts: None,
            scripts: Mutex::default(),
        }
    }

    /// The user's login, whose environment programs run with.
    pub fn login(&self) -> &Arc<UserLogin> {
        &self.login
    }

    /// This registry, with the hosts of the scripts `read` gives.
    pub fn with_scripts(self, read: ReadScripts) -> Self {
        Self {
            read_scripts: Some(read),
            ..self
        }
    }

    /// This registry with the scripts that are on now, for one search that
    /// asks of many repositories: each answer of `self` reads the files.
    pub async fn as_of_now(&self) -> Self {
        Self {
            gh: Arc::clone(&self.gh),
            builtins: self.builtins.clone(),
            login: Arc::clone(&self.login),
            read_scripts: None,
            scripts: Mutex::new(self.scripts_now().await),
        }
    }

    /// The forge that serves `host`, in lowercase:
    ///
    /// 1. the script that names it, the user's own before a built-in one;
    /// 2. the built-in provider for github.com or gitlab.com;
    /// 3. a script for every server its program is signed in to, if it is to
    ///    `host`, the user's own first;
    /// 4. the built-in `gh` while `gh_signed_in` says it holds a sign-in for
    ///    it. A caller asks the `gh` it would run, with the environment it
    ///    would run it in;
    /// 5. otherwise none.
    ///
    /// # Errors
    ///
    /// When none serves it and a program couldn't tell.
    pub(crate) async fn serving<Asked, E>(
        &self,
        host: &str,
        gh_signed_in: impl FnOnce() -> Asked,
    ) -> Result<Option<Served>, E>
    where
        Asked: Future<Output = Result<bool, E>>,
        E: From<CallFailed>,
    {
        let scripts = self.scripts_now().await;
        if let Some(trusted) = self.trusted_among(&scripts, host) {
            return Ok(Some(trusted));
        }
        // A program takes an empty host as its default one.
        if ForgeHost::try_from(host.to_owned()).is_err() {
            return Ok(None);
        }
        let served = |forge| Served {
            host: host.to_owned(),
            source: ForgeSource::SignedIn,
            forge,
        };
        let unsure = match scripts.signed_in_to(host, &self.login).await {
            Ok(Some(forge)) => return Ok(Some(served(forge))),
            Ok(None) => None,
            Err(failed) => Some(failed),
        };
        match (gh_signed_in().await?, unsure) {
            (true, _) => Ok(Some(served(Arc::clone(&self.gh)))),
            (false, Some(failed)) => Err(failed.into()),
            (false, None) => Ok(None),
        }
    }

    /// The forge of `host` for a read, which the daemon makes in its own
    /// environment ([`Self::serving`]).
    pub(super) async fn reading(&self, host: &str) -> Result<Arc<dyn Forge>, ReadError> {
        match self.serving(host, || self.gh.signed_in(host)).await? {
            Some(served) => Ok(served.forge),
            None => Err(ReadError::NoForge(self.unserved(host).await)),
        }
    }

    /// Why nothing can be done on `host`, which no forge serves, for people:
    /// with the way back if its built-in script is off.
    pub(crate) async fn unserved(&self, host: &str) -> String {
        let scripts = self.scripts_now().await;
        let mut off = scripts.files.iter().filter(|file| !file.on);
        let found = off.find_map(|file| Some((file, file.connects(host)?)));
        match found {
            Some((file, name)) => {
                let id = file.name.rsplit('/').next().unwrap_or(&file.name);
                format!("{name} is turned off, so Rho can't read pull requests on {host}. Turn it on in Settings → Git or run `rho extensions enable {id}`.")
            }
            None => no_forge(host),
        }
    }

    /// The forge of `host` if it is trusted, given `scripts`.
    fn trusted_among(&self, scripts: &Scripts, host: &str) -> Option<Served> {
        let (source, forge) = match scripts.by_host.get(host) {
            Some((from, forge)) => (*from, forge),
            None => (ForgeSource::BuiltIn, self.builtins.get(host)?),
        };
        Some(Served {
            host: host.to_owned(),
            source,
            forge: Arc::clone(forge),
        })
    }

    pub(super) async fn trusted_host(&self, host: &str) -> Option<Arc<dyn Forge>> {
        let scripts = self.scripts_now().await;
        self.trusted_among(&scripts, host)
            .map(|served| served.forge)
    }

    /// The forge of `host`, where a workspace's `origin` is: one that is
    /// trusted, or a script whose program is signed in to it. It says how the
    /// host names its repositories and pull requests.
    pub(super) async fn of_origin(&self, host: &str) -> Option<Arc<dyn Forge>> {
        let scripts = self.scripts_now().await;
        if let Some(trusted) = self.trusted_among(&scripts, host) {
            return Some(trusted.forge);
        }
        // A program that can't tell is asked again by the read.
        scripts
            .signed_in_to(host, &self.login)
            .await
            .unwrap_or_default()
    }

    /// The script that names `host`, if one does.
    pub(crate) async fn script(&self, host: &str) -> Option<Arc<ScriptForge>> {
        self.trusted_host(host).await?.script()
    }

    /// The script of each trusted host that has one, by host.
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

    /// The forges of the trusted hosts, in order.
    pub async fn trusted(&self) -> Vec<Served> {
        let scripts = self.scripts_now().await;
        let hosts: BTreeSet<&String> = self.builtins.keys().chain(scripts.by_host.keys()).collect();
        hosts
            .into_iter()
            .filter_map(|host| self.trusted_among(&scripts, host))
            .collect()
    }

    /// The trusted hosts' forges, and those of the servers rho was asked
    /// about that a script's program was signed in to then. Programs name no
    /// others without asking each server. Runs no program: each forge's own
    /// status says whether the sign-in still holds.
    pub async fn known(&self) -> Vec<Served> {
        let scripts = self.scripts_now().await;
        let mut known = self.trusted().await;
        known.extend(scripts.signed_in().iter().filter_map(|(host, said)| {
            Some(Served {
                host: host.clone(),
                source: ForgeSource::SignedIn,
                forge: Arc::clone(said.forge.as_ref()?),
            })
        }));
        known
    }

    /// The scripts that are on now.
    async fn scripts_now(&self) -> Arc<Scripts> {
        let files = match &self.read_scripts {
            Some(read) => read().await,
            None => return Arc::clone(&self.last_scripts()),
        };
        {
            let last = self.last_scripts();
            if last.files == files {
                return Arc::clone(&last);
            }
        }
        let login = Arc::clone(&self.login);
        // Never on the main thread, whose stack is 1 MiB on Windows: a debug
        // build overflows that.
        let read = tokio::task::spawn_blocking(move || Arc::new(Scripts::read(files, &login)));
        let read = read
            .await
            .inspect_err(|error| tracing::warn!(%error, "could not load Git host scripts"));
        let mut last = self.last_scripts();
        if let Ok(read) = read {
            *last = read;
        }
        Arc::clone(&last)
    }

    fn last_scripts(&self) -> MutexGuard<'_, Arc<Scripts>> {
        self.scripts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This registry with `forge` for `host`, as a script has one.
    #[cfg(test)]
    fn with(self, host: &str, forge: Arc<dyn Forge>) -> Self {
        let scripts = Scripts {
            by_host: BTreeMap::from([(host.to_owned(), (ForgeSource::Extension, forge))]),
            ..Scripts::default()
        };
        Self {
            scripts: Mutex::new(Arc::new(scripts)),
            ..self
        }
    }
}

impl Scripts {
    fn read(files: Vec<ScriptFile>, login: &Arc<UserLogin>) -> Self {
        let mut read = Self::default();
        for file in files.iter().filter(|file| file.on) {
            // The extension list showed a wrong declaration before this.
            let hosts = HostScript::read(&file.name, &file.source)
                .inspect_err(|error| tracing::warn!(%error, file = file.name, "could not load"))
                .unwrap_or_default();
            for script in hosts {
                if script.host == ANY_HOST {
                    read.for_signed_in.push(script);
                    continue;
                }
                read.by_host.entry(script.host.clone()).or_insert_with(|| {
                    let forge = ScriptForge::new(script, Arc::clone(login));
                    (file.from, Arc::new(forge))
                });
            }
        }
        Self { files, ..read }
    }

    /// The forge of the first script whose program is signed in to `host`,
    /// which none names. Nothing asks the host itself.
    ///
    /// # Errors
    ///
    /// When none is and one couldn't tell.
    async fn signed_in_to(
        &self,
        host: &str,
        login: &Arc<UserLogin>,
    ) -> Result<Option<Arc<dyn Forge>>, CallFailed> {
        if let Some(said) = self.signed_in().get(host) {
            if said.at.elapsed() < SIGNED_IN_FOR {
                return Ok(said.forge.clone());
            }
        }
        let mut unsure = None;
        let mut found: Option<Arc<dyn Forge>> = None;
        for script in &self.for_signed_in {
            let forge = ScriptForge::new(script.at(host), Arc::clone(login));
            match forge.is_signed_in().await {
                Ok(true) => {
                    found = Some(Arc::new(forge));
                    break;
                }
                Ok(false) => {}
                Err(failed) => {
                    unsure.get_or_insert(failed);
                }
            }
        }
        if let (None, Some(failed)) = (&found, unsure) {
            return Err(failed);
        }
        let said = SignedIn {
            at: Instant::now(),
            forge: found.clone(),
        };
        self.signed_in().insert(host.to_owned(), said);
        Ok(found)
    }

    fn signed_in(&self) -> MutexGuard<'_, BTreeMap<String, SignedIn>> {
        self.signed_in
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why nothing can be done on `host`, which no forge serves, for people.
pub(crate) fn no_forge(host: &str) -> String {
    format!(
        "Nothing on this machine is signed in to {host}, so Rho can't read its pull requests. Sign in with `gh auth login --hostname {host}` for GitHub Enterprise or `tea login add` for Gitea and Forgejo. Any other Git host needs an extension."
    )
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
