//! Which calls of the daemon's sessions some TUI already told, in a file
//! the TUIs of one rho home share, so that several open ones notify once.
//! The daemon cannot say it: it knows who saw a session, not who was told.

use std::{collections::BTreeMap, fs::OpenOptions, io, path::Path, time::Duration};

use rho_providers::file_lock::FileLock;
use serde::{Deserialize, Serialize};

use super::session_states::{asking, Call, Calling};
use rho_atomic_file::{write_bytes_atomically_with_durability, WriteDurability};

/// The file, under the rho home.
const FILE: &str = "told-calls.json";

/// How long to wait for the lock: 50 ms in all, as the event loop waits
/// with it. Measured (2026-12-23, debug build, 100 sessions, a busy machine):
/// a claim takes 0.2 ms, and the slowest of 500 took 10 ms. A call is told
/// rather than lost when the lock stays busy.
const RETRY: Duration = Duration::from_millis(2);
const RETRIES: u32 = 25;

/// What was told of a session: the requests last told, when the newest thing
/// told on its surfaces began to wait, and the newest turn's end.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    requests: Vec<u64>,
    newest_at_ms: Option<u64>,
    ended_at_ms: Option<u64>,
    bot_chat: bool,
}

/// Claims `due` for this TUI: those that no other told, and only the ask when
/// a session's turn also ended. Forgets the sessions that are not among
/// `calling`, except for surface items and bot messages that may return.
/// A file that cannot be used claims them all: twice is better
/// than never.
pub(super) fn claim(due: Vec<Calling>, calling: &[Calling]) -> Vec<Calling> {
    let claimed = rho_other_agents::paths::rho_dir().and_then(|rho_home| {
        Ok(claim_in(
            &rho_other_agents::paths::state_path(&rho_home, "tui").join(FILE),
            &due,
            calling,
        )?)
    });
    match claimed {
        Ok(claimed) => claimed,
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::tui::told_calls", error = %format!("{error:#}"), "could not claim the sessions' calls");
            due
        }
    }
}

fn claim_in(path: &Path, due: &[Calling], calling: &[Calling]) -> io::Result<Vec<Calling>> {
    let _lock = lock(path)?;
    let mut told: BTreeMap<String, Told> = match std::fs::read(path) {
        // A file no TUI can read is as good as none.
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error),
    };
    told.retain(|session, told| {
        let mut calling = calling.iter();
        if !calling.any(|calling| calling.session.as_str() == session) {
            told.requests.clear();
            // A silent bot turn restores the earlier unread end (registry_seen).
            if !told.bot_chat {
                told.ended_at_ms = None;
            }
        }
        *told != Told::default()
    });
    let mut claimed = due.to_vec();
    claimed.retain(|due| told.entry(due.session.to_string()).or_default().take(due));
    if !claimed.is_empty() {
        write_bytes_atomically_with_durability(
            path,
            &serde_json::to_vec(&told)?,
            WriteDurability::Replaceable,
        )?;
    }
    let asks = asking(&claimed);
    claimed
        .retain(|told| matches!(told.call, Call::NeedsYou { .. }) || !asks.contains(&told.session));
    Ok(claimed)
}

impl Told {
    /// Notes `calling` as told: whether some of it was not.
    fn take(&mut self, calling: &Calling) -> bool {
        match &calling.call {
            Call::NeedsYou { requests, .. } => {
                let untold = |request| !self.requests.contains(request);
                let new = (requests.is_empty() && calling.newest_at_ms.is_none())
                    || calling.newest_at_ms > self.newest_at_ms
                    || requests.iter().any(untold);
                if new {
                    self.newest_at_ms = self.newest_at_ms.max(calling.newest_at_ms);
                    self.requests.clone_from(requests);
                }
                new
            }
            Call::Failed { ended_at_ms } | Call::Done { ended_at_ms, .. } => {
                let new = self.ended_at_ms.is_none_or(|last| last < *ended_at_ms);
                if new {
                    self.ended_at_ms = Some(*ended_at_ms);
                    self.bot_chat = !calling.counted;
                }
                new
            }
        }
    }
}

fn lock(path: &Path) -> io::Result<FileLock> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    FileLock::acquire_with_retry(file, RETRIES, RETRY)
}

#[cfg(test)]
#[path = "told_calls_tests.rs"]
mod tests;
