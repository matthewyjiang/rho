//! Serialize a rotating grant, not the whole credential document.
use std::{
    fs::{File, TryLockError},
    io::{Read, Seek},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::file_permissions::{ensure_private_directory, open_private_file, PrivateFileOpen};
use crate::auth::renewal::{process_kind, RENEWAL_TIMEOUT};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct LockError(String);

fn unavailable() -> LockError {
    LockError(
        "could not lock this sign-in; check credential folder permissions and try again".into(),
    )
}

#[derive(Serialize, Deserialize)]
enum Step {
    Store,
    Provider,
}

#[derive(Serialize, Deserialize)]
struct Holder {
    pid: u32,
    machine: String,
    kind: String,
    step: Step,
    since: SystemTime,
}

fn machine() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

impl Holder {
    fn describe(self) -> Option<String> {
        if !matches!(
            self.kind.as_str(),
            "daemon" | "rho run" | "workflow" | "rho"
        ) || self.machine.is_empty()
            || !self
                .machine
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        {
            return None;
        }
        let location = if self.machine == machine() {
            String::new()
        } else {
            format!(" on {}", self.machine)
        };
        let who = format!("{} (pid {}){location}", self.kind, self.pid);
        let advice = match self.step {
            Step::Store => "may be waiting for keychain access; check for a prompt",
            Step::Provider if self.since.elapsed().is_ok_and(|age| age > RENEWAL_TIMEOUT) => {
                if self.kind == "daemon" {
                    "isn't responding; try `rho daemon stop` there (running turns stop); if that fails, verify the pid before ending it"
                } else {
                    "isn't responding; verify the pid before ending it"
                }
            }
            Step::Provider => "is still renewing this sign-in",
        };
        Some(format!("{who} {advice}"))
    }
}

pub(crate) struct Lease {
    _lock: File,
    note: File,
}

impl Lease {
    fn record(&self, step: Step) {
        let mut note = &self.note;
        if note.rewind().and_then(|()| note.set_len(0)).is_ok() {
            let _ = serde_json::to_writer(
                &mut note,
                &Holder {
                    pid: std::process::id(),
                    machine: machine(),
                    kind: process_kind().into(),
                    step,
                    since: SystemTime::now(),
                },
            );
        }
    }

    pub(super) fn provider(&self) {
        self.record(Step::Provider);
    }
    pub(super) fn store(&self) {
        self.record(Step::Store);
    }
}

#[derive(Clone)]
pub(crate) struct LockPath(PathBuf);

fn open(path: &Path) -> Result<File, LockError> {
    open_private_file(path, PrivateFileOpen::OpenOrCreate).map_err(|_| unavailable())
}

fn take(file: &File) -> Result<bool, LockError> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(_)) => Err(unavailable()),
    }
}

// Match the application's accept loop cadence. File unlocks have no portable async notification.
pub(crate) const RETRY: Duration = Duration::from_millis(100);

impl LockPath {
    pub(super) fn new(directory: Option<&Path>, account: &str) -> Result<Self, LockError> {
        let directory = match directory {
            Some(path) => path.to_owned(),
            None => {
                // The OS keychain is shared even across different RHO_HOME values.
                let path = crate::paths::home_dir()
                    .ok_or_else(unavailable)?
                    .join(".rho/keychain-renewals");
                ensure_private_directory(&path).map_err(|_| unavailable())?;
                path
            }
        };
        let id = hex::encode(Sha256::digest(account.as_bytes()));
        Ok(Self(directory.join(format!("renew-{id}"))))
    }

    pub(super) fn acquire(&self) -> Result<Option<Lease>, LockError> {
        // Hold the note lock across acquisition and publication. Even a crash
        // before publishing cannot make a previous holder look current.
        let note = open(&self.0.with_extension("owner"))?;
        if !take(&note)? {
            return Ok(None);
        }
        let lock = open(&self.0.with_extension("lock"))?;
        if !take(&lock)? {
            return Ok(None);
        }
        note.set_len(0).map_err(|_| unavailable())?;
        let lease = Lease { _lock: lock, note };
        lease.store();
        lease.note.unlock().map_err(|_| unavailable())?;
        Ok(Some(lease))
    }

    fn holder(&self) -> Option<String> {
        let note = open(&self.0.with_extension("owner")).ok()?;
        if !take(&note).ok()? {
            return None;
        }
        let lock = open(&self.0.with_extension("lock")).ok()?;
        if take(&lock).ok()? {
            return None;
        }
        // A record has only a hostname and fixed-size process information.
        let holder: Holder =
            serde_json::from_reader(std::io::BufReader::new(note.take(1024))).ok()?;
        holder.describe()
    }

    pub(crate) fn timeout(&self, waited: Duration) -> LockError {
        let holder = self
            .holder()
            .unwrap_or_else(|| "another rho process may be renewing this sign-in".into());
        LockError(format!(
            "waited {} seconds for this sign-in; {holder}; try again",
            waited.as_secs()
        ))
    }
}

#[cfg(test)]
#[path = "process_lock_tests.rs"]
mod tests;
