//! Downloads the pinned chrome-headless-shell, verifies it and unpacks it.
//!
//! Each rho release pins one Chrome for Testing build ([`VERSION`]) and the
//! sha256 and size of each platform's archive, so a download that does not
//! match is refused before anything is unpacked. An [`Install`] keeps builds
//! under its root as `chrome-headless-shell/<version>/<platform>/`, moved into
//! place whole once unpacked, so a build is either there or absent.

use std::path::{Path, PathBuf};

mod download;
mod pin;
mod unpack;

pub use pin::VERSION;

/// A platform Chrome for Testing builds chrome-headless-shell for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Linux64,
    LinuxArm64,
    MacArm64,
    MacX64,
    Win64,
}

impl Platform {
    /// The platform this process runs on, or `None` where there is no
    /// chrome-headless-shell build to download. There, a system Chrome must
    /// be given as the executable instead.
    pub fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::Linux64),
            ("linux", "aarch64") => Some(Self::LinuxArm64),
            ("macos", "aarch64") => Some(Self::MacArm64),
            ("macos", "x86_64") => Some(Self::MacX64),
            ("windows", "x86_64") => Some(Self::Win64),
            _ => None,
        }
    }

    /// Chrome for Testing's name for the platform, as in its download URLs.
    pub fn name(self) -> &'static str {
        match self {
            Self::Linux64 => "linux64",
            Self::LinuxArm64 => "linux-arm64",
            Self::MacArm64 => "mac-arm64",
            Self::MacX64 => "mac-x64",
            Self::Win64 => "win64",
        }
    }

    fn executable_name(self) -> &'static str {
        match self {
            Self::Win64 => "chrome-headless-shell.exe",
            Self::Linux64 | Self::LinuxArm64 | Self::MacArm64 | Self::MacX64 => {
                "chrome-headless-shell"
            }
        }
    }
}

/// One platform's archive of the pinned build.
#[derive(Debug)]
struct PinnedArchive {
    /// Lowercase hex.
    sha256: &'static str,
    size: u64,
}

/// An archive to download and what it must be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Archive {
    pub(crate) url: String,
    /// Lowercase hex.
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

impl Archive {
    fn pinned(platform: Platform) -> Self {
        let pinned = pin::archive(platform);
        let name = platform.name();
        Self {
            url: format!(
                "https://storage.googleapis.com/chrome-for-testing-public/{VERSION}/{name}/chrome-headless-shell-{name}.zip"
            ),
            sha256: pinned.sha256.to_owned(),
            size: pinned.size,
        }
    }
}

/// How much of an archive has arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub downloaded: u64,
    pub total: u64,
}

/// Builds of chrome-headless-shell under one root directory, such as
/// `~/.rho/browser`.
#[derive(Debug, Clone)]
pub struct Install {
    root: PathBuf,
}

impl Install {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Where the pinned build's executable is, once installed.
    pub fn executable(&self, platform: Platform) -> PathBuf {
        let name = platform.name();
        self.build_dir(platform)
            .join(format!("chrome-headless-shell-{name}"))
            .join(platform.executable_name())
    }

    /// The pinned build's executable, if it is installed.
    pub fn installed(&self, platform: Platform) -> Option<PathBuf> {
        let executable = self.executable(platform);
        executable.is_file().then_some(executable)
    }

    /// Returns the pinned build's executable, downloading, verifying and
    /// unpacking it first if it is not installed. `progress` hears about the
    /// download as it arrives. Builds of older pins are removed whenever the
    /// pinned one is in place.
    ///
    /// The download has no time limit of its own: set one on `client`.
    pub async fn ensure(
        &self,
        platform: Platform,
        client: &reqwest::Client,
        progress: impl FnMut(Progress),
    ) -> Result<PathBuf, InstallError> {
        self.ensure_archive(platform, &Archive::pinned(platform), client, progress)
            .await
    }

    /// [`Install::ensure`] with the archive to download given, so tests can
    /// serve one.
    async fn ensure_archive(
        &self,
        platform: Platform,
        archive: &Archive,
        client: &reqwest::Client,
        progress: impl FnMut(Progress),
    ) -> Result<PathBuf, InstallError> {
        if let Some(executable) = self.installed(platform) {
            // An older build an older daemon kept from going last time may be
            // free now.
            self.remove_older_versions();
            return Ok(executable);
        }
        let version_dir = self.versions_dir().join(VERSION);
        let build_dir = version_dir.join(platform.name());
        // A build without its executable, say one antivirus quarantined, is
        // replaced rather than trusted.
        if build_dir.exists() {
            std::fs::remove_dir_all(&build_dir)
                .map_err(|source| InstallError::io(&build_dir, source))?;
        }
        std::fs::create_dir_all(&version_dir)
            .map_err(|source| InstallError::io(&version_dir, source))?;
        // Removed when dropped, on success and failure alike. One left by a
        // killed process stays until the pin moves and its version goes.
        let staging = tempfile::Builder::new()
            .prefix(".staging-")
            .tempdir_in(&version_dir)
            .map_err(|source| InstallError::io(&version_dir, source))?;
        let zip_path = staging.path().join("archive.zip");
        download::download(client, archive, &zip_path, progress).await?;
        // The blocking task owns the staging dir, so an install whose caller
        // stops waiting still finishes, or cleans up, rather than leaving a
        // partial build behind.
        let target = build_dir.clone();
        let moved = tokio::task::spawn_blocking(move || {
            let unpacked = staging.path().join("unpacked");
            unpack::unpack(&staging.path().join("archive.zip"), &unpacked)?;
            Ok::<_, InstallError>(std::fs::rename(&unpacked, &target))
        });
        let moved = match moved.await {
            Ok(result) => result?,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        };
        if let Err(source) = moved {
            // Another process may have installed it first; its copy is the
            // same build.
            if self.installed(platform).is_none() {
                return Err(InstallError::io(&build_dir, source));
            }
        }
        self.remove_older_versions();
        self.installed(platform)
            .ok_or_else(|| InstallError::MissingExecutable {
                path: self.executable(platform),
            })
    }

    fn versions_dir(&self) -> PathBuf {
        self.root.join("chrome-headless-shell")
    }

    fn build_dir(&self, platform: Platform) -> PathBuf {
        self.versions_dir().join(VERSION).join(platform.name())
    }

    /// Removes builds of versions older than [`VERSION`]; the Linux x64 build
    /// of 158.0.8127.88 is 296 MB unpacked. Newer builds stay, since a newer
    /// rho may share the root with this one, as while an older daemon runs
    /// on after an upgrade.
    ///
    /// A build is renamed aside before it is deleted, so it goes whole or not
    /// at all. Windows refuses to rename a directory while a file in it is
    /// open, so a build an older daemon still runs stays, intact, until a
    /// later call; deleting it in place could take some of its files and
    /// leave the running executable, which [`Install::installed`] would then
    /// trust. A build renamed aside but not yet deleted goes on a later pass.
    fn remove_older_versions(&self) {
        let versions_dir = self.versions_dir();
        let Ok(entries) = std::fs::read_dir(&versions_dir) else {
            return;
        };
        let names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
        let pinned = parse_version(VERSION);
        for name in names {
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(REMOVING) {
                let _ = std::fs::remove_dir_all(versions_dir.join(name));
                continue;
            }
            let version = parse_version(name);
            if version.is_none() || version >= pinned {
                continue;
            }
            let aside = versions_dir.join(format!("{REMOVING}{name}"));
            if std::fs::rename(versions_dir.join(name), &aside).is_ok() {
                let _ = std::fs::remove_dir_all(&aside);
            }
        }
    }
}

/// The prefix of a build's directory while it is being removed.
const REMOVING: &str = ".removing-";

/// A Chrome version, `major.minor.build.patch`, as comparable numbers.
fn parse_version(version: &str) -> Option<[u32; 4]> {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let parsed = [
        parts.next()??,
        parts.next()??,
        parts.next()??,
        parts.next()??,
    ];
    parts.next().is_none().then_some(parsed)
}

/// Why chrome-headless-shell could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not download {url}: {source}")]
    Download {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    /// The archive is larger than the pinned size, so the download stopped.
    #[error("the download from {url} is larger than its pinned {limit} bytes")]
    TooLarge { url: String, limit: u64 },
    #[error("the download from {url} is {actual} bytes, not its pinned {expected}")]
    SizeMismatch {
        url: String,
        expected: u64,
        actual: u64,
    },
    #[error("the download from {url} has sha256 {actual}, not its pinned {expected}")]
    ChecksumMismatch {
        url: String,
        expected: String,
        actual: String,
    },
    #[error("could not unpack the archive: {0}")]
    Unpack(#[source] zip::result::ZipError),
    /// An entry would land outside the build. The archive matched its pinned
    /// sha256, so this only guards against a bad pin.
    #[error("the archive's entry {name} {reason}")]
    UnsafeEntry { name: String, reason: UnsafeEntry },
    /// The archive unpacked without the executable where the pin says it is.
    #[error("the archive has no executable at {}", path.display())]
    MissingExecutable { path: PathBuf },
}

/// Why an archive entry is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnsafeEntry {
    #[error("leaves the archive")]
    Escapes,
    #[error("is a symlink")]
    Symlink,
}

impl InstallError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_owned(),
            source,
        }
    }
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
