//! Installs the guest pack from a Rho UI release, for a person's frontend
//! (`rho/host/guest/install`), as Rho UI's own scripts do where it can run
//! them: into `guest` in the rho home, with a record beside the pack that
//! names its release.
//!
//! Whichever connection asks, the install is the daemon's
//! ([`crate::app::daemon_host::installs`]). Calls for one version join; those
//! for different ones take turns, and each looks again at what is there once
//! its turn comes, so the newest release asked for stays and nobody swaps
//! packs back and forth.

use std::{
    fmt, fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
    time::{Duration, SystemTime},
};

use reqwest::{redirect, StatusCode};
use rho_daemon_link::release_lookup::{redirected_tag, LookupError};
use rho_protocol::{ErrorCode, RpcError};
use rho_sdk::CancellationToken;
use tokio::sync::Mutex;

use super::pack::{Pack, MAX_PACK, NAME};
use crate::{
    app::daemon_host::{
        installs::{Install, Installs},
        machine::failed,
    },
    update::verify_checksum,
};

/// Where every pack comes from: a call names no address.
const RELEASES: &str = "https://github.com/matthewyjiang/rho-ui/releases";
/// The file of a release that lists its files' SHA-256.
const SUMS: &str = "SHA256SUMS";
/// The file beside the pack that names its release, as Rho UI reads it.
const RECORD: &str = "rho-ui-guest-v1.release";
/// Begins the name of the folder an install works in, as Rho UI's scripts
/// name theirs, so each removes what the other left.
const WORK_PREFIX: &str = ".rho-ui-";
/// How long an install's folder goes unwritten before it counts as left by a
/// killed one: what Rho UI's scripts, which may be writing there now, use.
const LEFT_BEHIND: Duration = Duration::from_hours(1);

/// A Rho UI release, `<major>.<minor>.<patch>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version([u64; 3]);

impl FromStr for Version {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut parts = text.split('.').map(|part| {
            // `parse` alone also takes a leading `+`.
            let digits = part.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten().ok_or(())
        });
        let mut next = || parts.next().ok_or(())?;
        let version = Self([next()?, next()?, next()?]);
        parts.next().is_none().then_some(version).ok_or(())
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self([major, minor, patch]) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// Why the pack was not installed, for a person.
#[derive(Clone, Debug, thiserror::Error)]
enum InstallError {
    #[error(transparent)]
    GitHub(#[from] LookupError),
    #[error("GitHub names no Rho UI release")]
    NoRelease,
    #[error("Rho UI {0} has no guest page to download")]
    Unreleased(Version),
    #[error("{file} of Rho UI {version} is over the limit of {MAX_PACK} bytes: {size}")]
    TooLarge {
        file: &'static str,
        version: Version,
        /// What it holds, or how much of it came before rho gave up.
        size: u64,
    },
    #[error("the download of Rho UI {version}'s guest page is damaged: {why}")]
    Mismatch { version: Version, why: String },
    #[error("this rho can't read the guest page of Rho UI {version}: {why}")]
    Unusable { version: Version, why: String },
    #[error("could not write to {}: {why}", folder.display())]
    Folder { folder: PathBuf, why: String },
    #[error("the daemon is stopping, so it stopped the install; ask again once it runs")]
    Stopped,
    #[error("the install stopped unexpectedly")]
    Panicked,
}

type Outcome = Result<Version, InstallError>;

/// The installs of the guest pack.
pub(in crate::app::daemon_host) struct GuestInstalls {
    guest: Arc<GuestFolder>,
    /// By the oldest release that will do.
    installs: Arc<Installs<Version, Outcome>>,
    /// Of the newest release's version, each ending with the install it
    /// started or joined, so that goes on without who asked too.
    lookups: Installs<(), Result<Install<Outcome>, InstallError>>,
}

impl GuestInstalls {
    /// The installs into the rho home `rho_home`, which `stop` cuts short.
    /// Whoever reads the pack holds `loading`, as an install does while it
    /// replaces it.
    pub(in crate::app::daemon_host) fn new(
        rho_home: &Path,
        loading: Arc<Mutex<()>>,
        stop: CancellationToken,
    ) -> Self {
        let source = Source {
            releases: RELEASES.to_owned(),
            connect: Duration::from_secs(15),
            silence: Duration::from_secs(60),
        };
        Self::from_source(source, rho_home, loading, stop)
    }

    fn from_source(
        source: Source,
        rho_home: &Path,
        loading: Arc<Mutex<()>>,
        stop: CancellationToken,
    ) -> Self {
        Self {
            guest: Arc::new(GuestFolder {
                path: rho_other_agents::paths::state_path(rho_home, "guest"),
                source,
                loading,
                turn: Mutex::default(),
            }),
            installs: Arc::new(Installs::new(stop.clone())),
            lookups: Installs::new(stop),
        }
    }

    /// Installs the pack of Rho UI `version`, or of the newest release,
    /// unless one at least that new is there, and answers whose is there
    /// then.
    pub(in crate::app::daemon_host) async fn install(
        &self,
        version: Option<&str>,
    ) -> Result<String, RpcError> {
        let wanted = version
            .map(|version| {
                version.parse::<Version>().map_err(|()| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!(
                            "`version` must be a Rho UI release such as 0.31.0, not {version:?}"
                        ),
                    )
                })
            })
            .transpose()?;
        self.outcome(wanted)
            .await?
            .map(|version| version.to_string())
            .map_err(|error| failed(format!("could not install the guest page: {error}")))
    }

    /// How the install of `wanted` or newer, or of the newest release, ends;
    /// refused if the daemon already stops.
    async fn outcome(&self, wanted: Option<Version>) -> Result<Outcome, RpcError> {
        let install = match wanted {
            Some(version) => start(&self.guest, &self.installs, version)?,
            None => {
                let lookup = self.lookups.start_or_join((), |stop| {
                    let (guest, installs) = (Arc::clone(&self.guest), Arc::clone(&self.installs));
                    async move {
                        let newest = unless(&stop, guest.source.newest()).await?;
                        // Refused only as the daemon stops.
                        start(&guest, &installs, newest).map_err(|_| InstallError::Stopped)
                    }
                })?;
                match lookup.outcome().await {
                    Some(Ok(install)) => install,
                    Some(Err(error)) => return Ok(Err(error)),
                    None => return Ok(Err(InstallError::Panicked)),
                }
            }
        };
        Ok(install
            .outcome()
            .await
            .unwrap_or(Err(InstallError::Panicked)))
    }

    /// How many installs run now.
    pub(in crate::app::daemon_host) fn under_way(&self) -> usize {
        self.lookups.under_way() + self.installs.under_way()
    }

    /// Resolves once no install runs, for a daemon whose stop was requested.
    pub(in crate::app::daemon_host) async fn stopped(&self) {
        // First, as one may still start an install.
        self.lookups.stopped().await;
        self.installs.stopped().await;
    }

    /// Removes what installs a killed daemon ran left.
    pub(in crate::app::daemon_host) async fn sweep(&self) {
        let guest = Arc::clone(&self.guest);
        let _ = tokio::task::spawn_blocking(move || remove_left_behind(&guest.path)).await;
    }
}

/// Joins the install of the pack of `version` or newer, or starts it.
fn start(
    guest: &Arc<GuestFolder>,
    installs: &Installs<Version, Outcome>,
    version: Version,
) -> Result<Install<Outcome>, RpcError> {
    installs.start_or_join(version, |stop| {
        let guest = Arc::clone(guest);
        async move {
            let outcome = guest.install(version, &stop).await;
            match &outcome {
                Ok(installed) => tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::guest::install", %installed, "the guest page is installed"),
                Err(error) => tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::guest::install", %version, %error, "could not install the guest page"),
            }
            outcome
        }
    })
}

/// What `work` answers, unless `stop` is cancelled first.
async fn unless<T>(
    stop: &CancellationToken,
    work: impl std::future::Future<Output = Result<T, InstallError>>,
) -> Result<T, InstallError> {
    tokio::select! {
        biased;
        () = stop.cancelled() => Err(InstallError::Stopped),
        done = work => done,
    }
}

/// The folder the daemon reads the pack from.
struct GuestFolder {
    path: PathBuf,
    source: Source,
    /// Held by whoever reads the pack, and while it is replaced.
    loading: Arc<Mutex<()>>,
    /// Held by the install that downloads.
    turn: Mutex<()>,
}

/// A checked pack and its record, in a folder of their own, which goes with
/// this.
struct Staged(tempfile::TempDir);

impl GuestFolder {
    async fn install(self: Arc<Self>, wanted: Version, stop: &CancellationToken) -> Outcome {
        // Before its turn too: what is there already needs no wait.
        if let Some(there) = self.usable(wanted).await? {
            return Ok(there);
        }
        let _turn = unless(stop, async { Ok(self.turn.lock().await) }).await?;
        // The one before may have installed a pack that will do.
        if let Some(there) = self.usable(wanted).await? {
            return Ok(there);
        }
        // Tried first, so a folder that can't be written costs no download.
        // Rho UI's scripts may delete one that nothing is written to for an
        // hour, as a slow download would leave it, so that has none.
        self.blocking(|guest| {
            make_folder(guest)?;
            remove_left_behind(guest);
            work_folder(guest).map(drop)
        })
        .await?;
        let (pack, sum) = unless(stop, self.source.pack(wanted)).await?;
        // Past `stop`: file work would go on without its future, and be
        // killed midway as the daemon exits.
        let staged = self.stage(wanted, pack, sum).await?;
        self.replace(wanted, staged).await
    }

    /// [`usable`], while nothing replaces the pack.
    async fn usable(self: &Arc<Self>, wanted: Version) -> Result<Option<Version>, InstallError> {
        let _loading = self.loading.lock().await;
        self.blocking(move |guest| Ok(usable(guest, wanted))).await
    }

    /// Checks `pack`, downloaded as `version`'s, against `sum` and by reading
    /// it as sharing does.
    async fn stage(
        self: &Arc<Self>,
        version: Version,
        pack: Vec<u8>,
        sum: String,
    ) -> Result<Staged, InstallError> {
        self.blocking(move |guest| {
            verify_checksum(&pack, &sum).map_err(|error| InstallError::Mismatch {
                version,
                why: error.to_string(),
            })?;
            let work = work_folder(guest)?;
            let staged = work.path().join(NAME);
            fs::write(&staged, &pack).map_err(unwritten(guest))?;
            Pack::read(&staged).map_err(|error| InstallError::Unusable {
                version,
                why: error.to_string(),
            })?;
            fs::write(work.path().join(RECORD), format!("{version}\n"))
                .map_err(unwritten(guest))?;
            Ok(Staged(work))
        })
        .await
    }

    /// Puts `staged`, the pack of `version`, in place of the one that is
    /// there, unless that will do by now, and answers whose is there then. A
    /// link in use keeps the copy it loaded.
    async fn replace(self: &Arc<Self>, version: Version, Staged(work): Staged) -> Outcome {
        // Windows may not replace a file that is open.
        let _loading = self.loading.lock().await;
        self.blocking(move |guest| {
            // Rho UI's own script may have installed one meanwhile.
            if let Some(there) = usable(guest, version) {
                return Ok(there);
            }
            let there = |file: &str| guest.join(file);
            let staged = |file: &str| work.path().join(file);
            // Without a record between the two, a daemon killed there
            // downloads the pack again rather than trust a wrong one.
            let old_record = work.path().join("old-record");
            match fs::rename(there(RECORD), &old_record) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(unwritten(guest)(error))
                }
                _ => {}
            }
            if let Err(error) = fs::rename(staged(NAME), there(NAME)) {
                // The old pack stays, so its record does; there may be none.
                let _ = fs::rename(old_record, there(RECORD));
                return Err(unwritten(guest)(error));
            }
            fs::rename(staged(RECORD), there(RECORD)).map_err(unwritten(guest))?;
            Ok(version)
        })
        .await
    }

    /// Runs file work on the folder off the runtime's threads.
    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Path) -> Result<T, InstallError> + Send + 'static,
    ) -> Result<T, InstallError> {
        let guest = Arc::clone(self);
        tokio::task::spawn_blocking(move || work(&guest.path))
            .await
            .unwrap_or(Err(InstallError::Panicked))
    }
}

fn unwritten(folder: &Path) -> impl Fn(io::Error) -> InstallError + '_ {
    move |error| InstallError::Folder {
        folder: folder.to_owned(),
        why: error.to_string(),
    }
}

/// Makes the folder `guest`, for this user alone, unless it is there.
fn make_folder(guest: &Path) -> Result<(), InstallError> {
    match rho_other_agents::subagent::create_private_directory(guest) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(unwritten(guest)(error)),
        _ => Ok(()),
    }
}

/// A folder in `guest` for an install to work in, which goes with it.
fn work_folder(guest: &Path) -> Result<tempfile::TempDir, InstallError> {
    tempfile::Builder::new()
        .prefix(WORK_PREFIX)
        .tempdir_in(guest)
        .map_err(unwritten(guest))
}

/// The release of the pack in `guest`, if it is `wanted` or newer and this
/// rho can read the pack.
fn usable(guest: &Path, wanted: Version) -> Option<Version> {
    recorded(guest).filter(|there| *there >= wanted && Pack::read(&guest.join(NAME)).is_ok())
}

/// The release the record in `guest` names, if there is one.
fn recorded(guest: &Path) -> Option<Version> {
    let mut record = String::new();
    fs::File::open(guest.join(RECORD))
        .ok()?
        // Far more than a version takes.
        .take(256)
        .read_to_string(&mut record)
        .ok()?;
    record.trim().parse().ok()
}

/// The sum `sums` lists for `file`, if one line alone does.
fn listed_sum<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    let mut listed = sums.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let sum = words.next()?;
        (words.next() == Some(file)).then_some(sum)
    });
    listed.next().filter(|_| listed.next().is_none())
}

/// Removes the folders killed installs left in `guest`. One that can't be
/// read or removed stays.
fn remove_left_behind(guest: &Path) {
    let Some(before) = SystemTime::now().checked_sub(LEFT_BEHIND) else {
        return;
    };
    for entry in fs::read_dir(guest).into_iter().flatten().flatten() {
        let folder = entry.path();
        if entry.file_name().to_string_lossy().starts_with(WORK_PREFIX)
            && unwritten_since(&folder, before).unwrap_or(false)
        {
            if let Err(error) = fs::remove_dir_all(&folder) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::guest::install", folder = %folder.display(), %error, "could not delete what an install left");
            }
        }
    }
}

/// Whether neither `folder` nor a file in it was written since `time`.
fn unwritten_since(folder: &Path, time: SystemTime) -> io::Result<bool> {
    if folder.symlink_metadata()?.modified()? >= time {
        return Ok(false);
    }
    for file in fs::read_dir(folder)? {
        if file?.metadata()?.modified()? >= time {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Where releases come from. A download that moves at all has no limit.
//
// Tripwires, those of Rho UI's own installs (`CONNECT_SECS` and `STALL_SECS`
// in its `guest_pack.rs`): there GitHub took under 0.1 s to connect, 0.3 s to
// the first byte and 0.6 s for the pack's 24 MB.
struct Source {
    releases: String,
    /// How long connecting may take.
    connect: Duration,
    /// How long a request may go without receiving anything.
    silence: Duration,
}

impl Source {
    fn client(&self, redirects: redirect::Policy) -> Result<reqwest::Client, InstallError> {
        rho_sessions::tls::reqwest_client_builder()
            .user_agent("rho-coding-agent")
            .https_only(self.releases.starts_with("https:"))
            .redirect(redirects)
            .connect_timeout(self.connect)
            .read_timeout(self.silence)
            .build()
            .map_err(|error| self.unreachable(&error))
    }

    fn unreachable(&self, error: &reqwest::Error) -> InstallError {
        let limit = if error.is_connect() {
            self.connect
        } else {
            self.silence
        };
        LookupError::of(error, limit).into()
    }

    /// The version of the newest release.
    async fn newest(&self) -> Result<Version, InstallError> {
        // The redirect is the answer: it names the release.
        let answer = self
            .client(redirect::Policy::none())?
            .head(format!("{}/latest", self.releases))
            .send()
            .await
            .map_err(|error| self.unreachable(&error))?;
        if !answer.status().is_redirection() {
            return Err(LookupError::answered_by(&answer).into());
        }
        redirected_tag(&answer)
            .and_then(|tag| tag.strip_prefix('v')?.parse().ok())
            .ok_or(InstallError::NoRelease)
    }

    /// The pack of release `version`, unchecked, and the SHA-256 the release
    /// lists for it.
    async fn pack(&self, version: Version) -> Result<(Vec<u8>, String), InstallError> {
        let client = self.client(redirect::Policy::default())?;
        let sums = self.file(&client, version, SUMS).await?;
        let sum = listed_sum(&String::from_utf8_lossy(&sums), NAME)
            .ok_or(InstallError::Unreleased(version))?
            .to_owned();
        Ok((self.file(&client, version, NAME).await?, sum))
    }

    /// The bytes of `file` of release `version`.
    async fn file(
        &self,
        client: &reqwest::Client,
        version: Version,
        file: &'static str,
    ) -> Result<Vec<u8>, InstallError> {
        let mut answer = client
            .get(format!("{}/download/v{version}/{file}", self.releases))
            .send()
            .await
            .map_err(|error| self.unreachable(&error))?;
        if answer.status() == StatusCode::NOT_FOUND {
            return Err(InstallError::Unreleased(version));
        }
        if !answer.status().is_success() {
            return Err(LookupError::answered_by(&answer).into());
        }
        let within = |size: u64| {
            (size <= MAX_PACK)
                .then_some(())
                .ok_or(InstallError::TooLarge {
                    file,
                    version,
                    size,
                })
        };
        within(answer.content_length().unwrap_or(0))?;
        let mut bytes = Vec::new();
        while let Some(chunk) = answer
            .chunk()
            .await
            .map_err(|error| self.unreachable(&error))?
        {
            within((bytes.len() + chunk.len()) as u64)?;
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
