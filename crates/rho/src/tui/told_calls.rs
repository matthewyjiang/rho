//! Which calls of the daemon's sessions some TUI already told, in a file
//! the TUIs of one rho home share, so that several open ones notify once.
//! The daemon cannot say it: it knows who saw a session, not who was told.

use std::{collections::BTreeMap, io, path::Path, time::Duration};

use serde::{Deserialize, Serialize};

use super::session_states::{Call, Calling};
use crate::config_writer::{
    edit_lock::acquire_edit_lock, write_bytes_atomically_with_durability, WriteDurability,
};

/// The file, under the rho home.
const FILE: &str = "tui/told-calls.json";

/// How often a busy lock is tried again, and how many times. Whoever holds
/// it reads and writes one small file, which takes well under a
/// millisecond; a call is told rather than lost when the lock stays busy.
const RETRY: Duration = Duration::from_millis(2);
const TRIES: usize = 25;

/// The newest call of each kind told of a session.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    request: Option<u64>,
    ended_at_ms: Option<u64>,
}

/// Claims `due` for this TUI: those that no other told, nor a newer one of
/// the same session. Forgets the sessions that are not among `calling`. A
/// file that cannot be used claims them all: twice is better than never.
pub(super) fn claim(due: Vec<Calling>, calling: &[Calling]) -> Vec<Calling> {
    let claimed = crate::paths::rho_dir()
        .and_then(|rho_home| Ok(claim_in(&rho_home.join(FILE), &due, calling)?));
    match claimed {
        Ok(claimed) => claimed,
        Err(error) => {
            tracing::debug!(error = %format!("{error:#}"), "could not claim the sessions' calls");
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
    told.retain(|session, _| {
        calling
            .iter()
            .any(|calling| calling.session.as_str() == session)
    });
    let mut claimed = due.to_vec();
    claimed.retain(|due| {
        told.entry(due.session.to_string())
            .or_default()
            .take(due.call)
    });
    if !claimed.is_empty() {
        write_bytes_atomically_with_durability(
            path,
            &serde_json::to_vec(&told)?,
            WriteDurability::Replaceable,
        )?;
    }
    Ok(claimed)
}

impl Told {
    /// Notes `call` as told: whether it was not, nor a newer one.
    fn take(&mut self, call: Call) -> bool {
        let (last, this) = match call {
            Call::NeedsYou { request, .. } => (&mut self.request, request),
            Call::Failed { ended_at_ms } | Call::Done { ended_at_ms, .. } => {
                (&mut self.ended_at_ms, ended_at_ms)
            }
        };
        let new = last.is_none_or(|last| last < this);
        if new {
            *last = Some(this);
        }
        new
    }
}

fn lock(path: &Path) -> io::Result<impl Drop> {
    let mut tries = 1;
    loop {
        match acquire_edit_lock(path) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && tries < TRIES => {
                tries += 1;
                std::thread::sleep(RETRY);
            }
            locked => return locked,
        }
    }
}

#[cfg(test)]
#[path = "told_calls_tests.rs"]
mod tests;
