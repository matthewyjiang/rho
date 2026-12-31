//! The notices linked machines told this one of their sessions, for
//! sessions here, kept until a turn of the session each is for takes it
//! (`rho/mesh/notices`, `docs/mesh.md`): the receiving half of the outbox
//! (`outbox.rs`).
//!
//! A notice is kept on disk before the machine that sent it hears it was
//! kept ([`Received::take`]), and goes once delivered
//! ([`Received::delivered`]), so a restart here before then tells it as the
//! session it is for loads, as for a turn of this machine's. Each machine's
//! notices are numbered; this machine keeps the highest it took of each, and
//! takes none at or below it again, so a notice sent twice is told once.
//! Once the two machines are unlinked, this machine forgets the highest it
//! took ([`Received::forget`]) and takes whatever number comes next, should
//! the two link again; the sender's numbers go on rising.
//!
//! A machine is taken at its word only of the turns a session here asked
//! of it: a notice is kept only for a session here that prompted the
//! session it is of ([`Received::prompting`]), as a session's first prompt
//! starts the one it started there, so a linked machine, whatever its
//! grant, can't wake another session here. Any other is taken, so the
//! machine moves on, and dropped, which the daemon logs.
//!
//! This machine keeps notices of its own here too: that a session another
//! machine runs is heard of no more, as the two were unlinked
//! ([`Told::Detached`]), so the session that started it hears so once,
//! however it loads.
//!
//! They live in one file in the daemon's state directory, rewritten whole
//! on each change: the notices that wait for sessions that have yet to take
//! them, and each pair of sessions asked, kept until the two machines are
//! unlinked.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{
    DaemonId, DaemonIdentity, MeshNotice, MeshNoticeEvent, SessionAddress, SessionId,
};
use serde::{Deserialize, Serialize};

use rho_atomic_file::state_file;
use rho_sessions::app::peer_sessions::Unlinker;

/// The file's name in the daemon's state directory.
const FILE: &str = "mesh-received.json";

/// The notices kept for this machine's sessions. Cloning shares them.
#[derive(Clone)]
pub(crate) struct Received(Arc<Inner>);

struct Inner {
    path: PathBuf,
    state: Mutex<Stored>,
}

/// What the file keeps.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    /// The highest notice number taken of each machine.
    #[serde(default)]
    through: BTreeMap<DaemonId, u64>,
    /// The number the next notice kept here takes.
    #[serde(default)]
    next: u64,
    /// The notices no turn took yet, oldest first.
    #[serde(default)]
    kept: Vec<Kept>,
    /// For each machine, the turns asked of it.
    #[serde(default)]
    prompted: BTreeMap<DaemonId, BTreeSet<Asked>>,
}

/// A session here that prompted a session on another machine, which may
/// tell it how the turns it asked ended.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Asked {
    here: SessionId,
    there: SessionId,
}

/// One notice kept for a session here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Kept {
    /// Its number here, which its delivery names.
    pub(crate) id: u64,
    /// The machine whose session it is of, named as when it was kept.
    pub(crate) machine: DaemonIdentity,
    /// The session here it is for.
    pub(crate) to: SessionId,
    /// The session on `machine` it is of.
    pub(crate) about: SessionId,
    /// What names that session: its title, else its first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    pub(crate) told: Told,
}

/// What a kept notice tells.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "told", rename_all = "snake_case")]
pub(crate) enum Told {
    /// What its machine told.
    Event { event: MeshNoticeEvent },
    /// Nothing more will be heard of it: the two machines were unlinked, as
    /// `by` says.
    Detached { by: Unlinker },
}

impl Received {
    /// The notices kept in `state_dir`, read now. A file that cannot be
    /// read is logged and starts over, rather than stop the daemon: the
    /// notices it held are lost, and a machine's notices sent again are
    /// kept anew.
    pub(crate) fn load(state_dir: &Path) -> Self {
        let path = state_dir.join(FILE);
        let stored = match state_file::read(&path, "the notices of linked machines") {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::mesh::received",
                    error = %format!("{error:#}"),
                    path = %path.display(),
                    "could not read the notices linked machines told this one; keeping none"
                );
                Stored::default()
            }
        };
        Self(Arc::new(Inner {
            path,
            state: Mutex::new(stored),
        }))
    }

    /// Keeps that the session `from`, here, is about to prompt the session
    /// at `to`, so the notice of that turn's end is kept when it comes.
    /// Call before the prompt is sent.
    pub(crate) fn prompting(&self, from: &SessionId, to: &SessionAddress) -> anyhow::Result<()> {
        let mut state = self.state();
        let asked = Asked {
            here: from.clone(),
            there: to.session.clone(),
        };
        let prompted = state.prompted.entry(to.machine.clone()).or_default();
        if !prompted.insert(asked.clone()) {
            return Ok(());
        }
        let saved = self.save(&state);
        if saved.is_err() {
            if let Some(prompted) = state.prompted.get_mut(&to.machine) {
                prompted.remove(&asked);
            }
        }
        saved
    }

    /// Takes the notices of `notices` that `machine` sent and this machine
    /// has yet to take, keeping each for a session here that prompted the
    /// session it is of, and dropping any other: the highest number taken of `machine`, and the
    /// notices newly kept. Nothing is taken unless it is saved.
    pub(crate) fn take(
        &self,
        machine: &DaemonIdentity,
        notices: Vec<MeshNotice>,
    ) -> anyhow::Result<(u64, Vec<Kept>)> {
        let mut state = self.state();
        let before = state.clone();
        let taken_before = state.through.get(&machine.id).copied().unwrap_or(0);
        let mut through = taken_before;
        let mut taken = Vec::new();
        for notice in notices {
            if notice.seq <= through {
                continue;
            }
            through = notice.seq;
            let asked = Asked {
                here: notice.to.clone(),
                there: notice.about.clone(),
            };
            let asked = state
                .prompted
                .get(&machine.id)
                .is_some_and(|prompted| prompted.contains(&asked));
            if !asked {
                tracing::warn!(target: "rho_coding_agent::app::mesh::received", machine = %machine.name, daemon = %machine.id, to = %notice.to, about = %notice.about, "dropped a linked machine's notice for a session here that did not prompt the session it is of");
                continue;
            }
            let kept = Kept {
                id: state.next,
                machine: machine.clone(),
                to: notice.to,
                about: notice.about,
                name: notice.name,
                told: Told::Event {
                    event: notice.event,
                },
            };
            state.next += 1;
            state.kept.push(kept.clone());
            taken.push(kept);
        }
        if through == taken_before {
            return Ok((through, taken));
        }
        state.through.insert(machine.id.clone(), through);
        if let Err(error) = self.save(&state) {
            *state = before;
            return Err(error);
        }
        Ok((through, taken))
    }

    /// Keeps that the session `about` of `machine`, `name`d, which `to`
    /// started, is heard of no more, as `by` unlinked the two; `None` when
    /// it could not be saved, which is logged.
    pub(crate) fn detached(
        &self,
        machine: &DaemonIdentity,
        to: SessionId,
        about: SessionId,
        name: Option<String>,
        by: Unlinker,
    ) -> Option<Kept> {
        let mut state = self.state();
        let kept = Kept {
            id: state.next,
            machine: machine.clone(),
            to,
            about,
            name,
            told: Told::Detached { by },
        };
        state.next += 1;
        state.kept.push(kept.clone());
        if let Err(error) = self.save(&state) {
            state.kept.pop();
            state.next -= 1;
            tracing::warn!(target: "rho_coding_agent::app::mesh::received", error = %format!("{error:#}"), machine = %machine.name, "could not keep that a session on an unlinked machine is heard of no more");
            return None;
        }
        Some(kept)
    }

    /// The notices kept for session `to`, oldest first.
    pub(crate) fn kept_for(&self, to: &SessionId) -> Vec<Kept> {
        self.state()
            .kept
            .iter()
            .filter(|kept| kept.to == *to)
            .cloned()
            .collect()
    }

    /// Notice `id` was delivered: a turn of the session it is for took it.
    pub(crate) fn delivered(&self, id: u64) {
        let mut state = self.state();
        let before = state.kept.len();
        state.kept.retain(|kept| kept.id != id);
        if state.kept.len() == before {
            return;
        }
        if let Err(error) = self.save(&state) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::received", error = %format!("{error:#}"), "could not save that a linked machine's notice was delivered; it may be told again after a restart");
        }
    }

    /// The two machines were unlinked: the highest number taken of
    /// `machine` is forgotten, so its next notice is taken whatever its
    /// number, and the turns asked of it are forgotten. The notices kept of
    /// it stay, for the sessions they are for.
    pub(crate) fn forget(&self, machine: &DaemonId) {
        self.forget_where(|forgotten| forgotten == machine);
    }

    /// Forgets, as [`Self::forget`] does, every machine not in `linked`,
    /// the machines linked now, as the links are read: so a forget this
    /// daemon missed, as by stopping between unlinking a machine and
    /// forgetting it, or by failing to save it, still happens.
    pub(crate) fn keep_only(&self, linked: &HashSet<DaemonId>) {
        self.forget_where(|machine| !linked.contains(machine));
    }

    /// Forgets each machine `gone` says is, keeping what it held should
    /// that not save, so the next forget tries again.
    fn forget_where(&self, gone: impl Fn(&DaemonId) -> bool) {
        let mut state = self.state();
        let mut forgotten = state.clone();
        forgotten.through.retain(|machine, _| !gone(machine));
        forgotten.prompted.retain(|machine, _| !gone(machine));
        if (forgotten.through.len(), forgotten.prompted.len())
            == (state.through.len(), state.prompted.len())
        {
            return;
        }
        match self.save(&forgotten) {
            Ok(()) => *state = forgotten,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::mesh::received", error = %format!("{error:#}"), "could not save that an unlinked machine is forgotten; it is forgotten again as the links are next read");
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, Stored> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes `state` to the file, under its lock, so writes land in
    /// order.
    fn save(&self, state: &Stored) -> anyhow::Result<()> {
        state_file::write(&self.0.path, state)
    }
}

#[cfg(test)]
#[path = "received_tests.rs"]
mod tests;
