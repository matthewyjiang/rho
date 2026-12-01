//! `rho update` for a rho the install script put on Windows: rho downloads
//! the release's Windows archive, verifies it against its published SHA-256
//! as `install.ps1` does, and replaces its own executable. No shell runs: a
//! hidden PowerShell child got rho flagged by security software (rho#106).
//!
//! Windows refuses to write over the file of a running program, as this
//! rho, its daemon, and any open TUI are, but lets it be renamed. So the
//! running file moves aside within its directory, the new one takes its
//! name, and the processes that run the old file keep running it from
//! there. A later rho removes it once nothing runs it
//! ([`remove_moved_aside`]). If the new file cannot take the name, the old
//! one moves back, so a failed update leaves the rho that was there.

use std::{
    ffi::OsString,
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use sha2::{Digest, Sha256};

use crate::daemon;

const RELEASE_DOWNLOAD_URL: &str = "https://github.com/matthewyjiang/rho/releases/download";
/// The archive each release publishes for Windows, as `install.ps1` names it.
const ARCHIVE: &str = "rho-x86_64-pc-windows-msvc.zip";
/// The executable in [`ARCHIVE`].
const ARCHIVE_EXECUTABLE: &str = "rho.exe";

/// How long connecting to GitHub may take, as for the release lookup.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the download may go without receiving anything.
//
// Tripwire. The 3.9.0 archive (28.9 MB) downloaded in 1.37 s from a home
// connection. The limit is on silence, not on the whole download, so a slow
// link still finishes; 30 s without a byte means the transfer stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Downloads release `tag`, which holds rho `version`, verifies it, and puts
/// it in place of `installed`, the running rho. Returns where the old file
/// went.
pub(super) async fn update(tag: &str, version: &str, installed: &Path) -> anyhow::Result<PathBuf> {
    let url = format!("{RELEASE_DOWNLOAD_URL}/{tag}/{ARCHIVE}");
    println!("downloading {url}");
    let client = crate::reqwest_client_builder()
        .user_agent("rho-coding-agent")
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()?;
    let archive = download(&client, &url).await?;
    let checksum = download(&client, &format!("{url}.sha256")).await?;
    verify_checksum(&archive, &String::from_utf8_lossy(&checksum))
        .with_context(|| format!("could not verify {url}"))?;
    let executable = extract_executable(&archive)
        .with_context(|| format!("could not unpack {ARCHIVE_EXECUTABLE} from {url}"))?;

    remove_moved_aside(installed);
    let staged = stage(installed, &executable).with_context(|| {
        format!(
            "could not write the new rho next to {}",
            installed.display()
        )
    })?;
    let placed = match daemon::probe_version(&staged).await {
        Ok(printed) if printed == version => swap(installed, &staged).map_err(anyhow::Error::from),
        Ok(printed) => Err(anyhow::anyhow!(
            "the downloaded rho reports version {printed}, not {version}"
        )),
        Err(error) => Err(anyhow::Error::new(error).context("the downloaded rho does not run")),
    };
    if placed.is_err() {
        let _ = fs::remove_file(&staged);
    }
    placed
}

async fn download(client: &reqwest::Client, url: &str) -> anyhow::Result<Vec<u8>> {
    let bytes = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("could not download {url}"))?
        .bytes()
        .await
        .with_context(|| format!("could not download {url}"))?;
    Ok(bytes.to_vec())
}

/// Checks `archive` against `checksum`, a `.sha256` file's text: the hex
/// digest, then optionally whitespace and the file name.
fn verify_checksum(archive: &[u8], checksum: &str) -> anyhow::Result<()> {
    let Some(expected) = checksum.split_whitespace().next() else {
        anyhow::bail!("the published checksum is empty");
    };
    let actual = hex::encode(Sha256::digest(archive));
    if !expected.eq_ignore_ascii_case(&actual) {
        anyhow::bail!("its SHA-256 is {actual}, but the release publishes {expected}");
    }
    Ok(())
}

/// The bytes of [`ARCHIVE_EXECUTABLE`] in the zip `archive`.
fn extract_executable(archive: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(archive))?;
    let mut entry = archive.by_name(ARCHIVE_EXECUTABLE)?;
    let mut executable = Vec::new();
    entry.read_to_end(&mut executable)?;
    Ok(executable)
}

/// Writes `executable` next to `installed`, in the same directory so it can
/// be renamed into place, and returns its path.
fn stage(installed: &Path, executable: &[u8]) -> io::Result<PathBuf> {
    let staged = sibling(installed, &format!("new-{}", std::process::id()));
    fs::write(&staged, executable)?;
    Ok(staged)
}

/// Why [`swap`] did not put the new rho in place.
#[derive(Debug, thiserror::Error)]
pub(super) enum SwapError {
    #[error("could not move {} aside: {error}; it was left as it was", installed.display())]
    MoveAside {
        installed: PathBuf,
        error: io::Error,
    },
    #[error("could not move the new rho to {}: {error}; the previous rho was put back", installed.display())]
    Place {
        installed: PathBuf,
        error: io::Error,
    },
    #[error(
        "could not move the new rho to {}: {error}, nor put the previous rho back: {rollback}; move {} to {} to restore it",
        installed.display(), aside.display(), installed.display()
    )]
    Stranded {
        installed: PathBuf,
        aside: PathBuf,
        error: io::Error,
        rollback: io::Error,
    },
}

/// Puts `staged` at `installed`, moving the file there aside first, and
/// returns where it went. Unless the error says otherwise, a failure leaves
/// `installed` as it was.
fn swap(installed: &Path, staged: &Path) -> Result<PathBuf, SwapError> {
    let aside = sibling(installed, &format!("old-{}", unique_suffix()));
    fs::rename(installed, &aside).map_err(|error| SwapError::MoveAside {
        installed: installed.to_path_buf(),
        error,
    })?;
    let Err(error) = fs::rename(staged, installed) else {
        return Ok(aside);
    };
    match fs::rename(&aside, installed) {
        Ok(()) => Err(SwapError::Place {
            installed: installed.to_path_buf(),
            error,
        }),
        Err(rollback) => Err(SwapError::Stranded {
            installed: installed.to_path_buf(),
            aside,
            error,
            rollback,
        }),
    }
}

/// Removes the executables an update moved aside from `installed`'s
/// directory. One that a process still runs resists removal on Windows and
/// is left for a later run.
pub(crate) fn remove_moved_aside(installed: &Path) {
    let (Some(dir), Some(prefix)) = (installed.parent(), sibling_prefix(installed, "old-")) else {
        return;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = prefix.to_string_lossy();
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(&*prefix) {
            continue;
        }
        let path = entry.path();
        if let Err(error) = fs::remove_file(&path) {
            tracing::debug!(path = %path.display(), %error, "kept a rho executable an update moved aside");
        }
    }
}

/// `<dir>/<stem>.<tag><.extension>`, beside `installed`: `rho.old-1.exe`.
fn sibling(installed: &Path, tag: &str) -> PathBuf {
    let mut name = sibling_prefix(installed, tag).unwrap_or_else(|| OsString::from(tag));
    if let Some(extension) = installed.extension() {
        name.push(".");
        name.push(extension);
    }
    installed.with_file_name(name)
}

/// `<stem>.<tag>`, the start of [`sibling`]'s file name.
fn sibling_prefix(installed: &Path, tag: &str) -> Option<OsString> {
    let mut prefix = installed.file_stem()?.to_os_string();
    prefix.push(".");
    prefix.push(tag);
    Some(prefix)
}

/// Distinct for each update: the time in nanoseconds and this process.
fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{nanos}-{}", std::process::id())
}

#[cfg(test)]
#[path = "update_in_place_tests.rs"]
mod tests;
