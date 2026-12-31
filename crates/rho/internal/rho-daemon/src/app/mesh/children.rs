//! The sessions this daemon's sessions started on linked machines through
//! session control (remote children), as this daemon last heard of them:
//! which machine and session, the session here that started it, the
//! workspace it works in there, and its title and job state as last heard.
//! `rho/session/list_detailed` lists them
//! ([`rho_protocol::SessionListDetailedResponse::remote`]), so a client
//! folds a worker on another machine under the session that started it,
//! even while that machine sleeps. So does it the sessions an outside agent
//! holding an MCP server token, and no session here, started, under the
//! token ([`rho_protocol::SessionListDetailedResponse::remote_by_holder`]).
//!
//! They live in one file in the daemon's state directory, rewritten whole
//! on each change and read once as the daemon starts. A child is recorded
//! as its `new` answers and refreshed whenever session control hears of it
//! again: a `wait`, a `list` of its machine, an action's title, and each
//! notice its machine tells of it (`received.rs`). Once the two machines are
//! unlinked, it is marked detached ([`RemoteChildren::detach`]): nothing more
//! is heard of it.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{
    DaemonId, HolderRemoteSession, JobState, JobSummary, RemoteSessionSummary, SessionAddress,
    SessionId,
};
use serde::{Deserialize, Serialize};

use tokio::sync::watch;

#[path = "children_follow.rs"]
mod follow;
pub(super) use follow::follow;
use rho_atomic_file::state_file;

use rho_sessions::app::unix_ms;

/// The file's name in the daemon's state directory.
const FILE: &str = "remote-children.json";

/// The remote children of this daemon's sessions. Cloning shares them.
#[derive(Clone)]
pub(crate) struct RemoteChildren(Arc<Inner>);

struct Inner {
    path: PathBuf,
    children: Mutex<Vec<RemoteChild>>,
    changed: watch::Sender<()>,
    started: watch::Sender<()>,
    writing: Mutex<()>,
    pending: std::sync::atomic::AtomicBool,
}

/// One remote child, as its file keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RemoteChild {
    /// The session, on its machine.
    pub(crate) address: SessionAddress,
    /// What this machine called that machine when it last heard of it.
    pub(crate) machine: String,
    /// Whose call here started it.
    #[serde(flatten)]
    pub(crate) starter: ChildStarter,
    /// Its workspace on its machine, as it was started in.
    pub(crate) cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<JobState>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "follow::save_job"
    )]
    pub(crate) job: Option<JobSummary>,
    /// Unix seconds when this daemon last heard of it.
    pub(crate) updated_at: u64,
    /// Unix seconds since when nothing more is heard of it, as the two
    /// machines were unlinked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) detached_since: Option<u64>,
}

/// Whose call here started a remote child. Kept flat in the child's
/// record, so a record from before holders reads as a session's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum ChildStarter {
    Session {
        /// The session here that started it.
        parent: SessionId,
        /// The workspace that session works in, which a list naming a
        /// workspace filters by.
        parent_workspace: PathBuf,
    },
    /// An outside agent with no session here, by the name of the MCP
    /// server token it called with.
    Holder { holder: String },
}

/// What session control heard of a remote child.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Heard {
    pub(crate) machine: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) state: Option<JobState>,
}

impl RemoteChildren {
    /// The remote children kept in `state_dir`, read now. A file that
    /// cannot be read is logged and starts the list over, rather than stop
    /// the daemon: the children are a view, which the next actions refresh.
    pub(crate) fn load(state_dir: &Path) -> Self {
        let path = state_dir.join(FILE);
        let children = match state_file::read(&path, "a list of remote sessions") {
            Ok(children) => children,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::mesh::children",
                    error = %format!("{error:#}"),
                    path = %path.display(),
                    "could not read the sessions this daemon's sessions started on other machines; listing none"
                );
                Vec::new()
            }
        };
        Self(Arc::new(Inner {
            path,
            children: Mutex::new(children),
            changed: watch::Sender::new(()),
            started: watch::Sender::new(()),
            writing: Mutex::new(()),
            pending: Default::default(),
        }))
    }

    /// Records `child`, which a session here just started, replacing any
    /// record of the same session.
    pub(crate) fn started(&self, child: RemoteChild) {
        let mut children = self.lock();
        children.retain(|kept| kept.address != child.address);
        children.push(child);
        self.0.started.send_replace(());
        drop(children);
        self.0.changed.send_replace(());
        self.save();
    }

    /// Whether `parent`, a session here, started the session at `address`.
    pub(crate) fn started_by(&self, address: &SessionAddress, parent: &SessionId) -> bool {
        self.lock()
            .iter()
            .any(|child| {
                child.address == *address
                    && matches!(&child.starter, ChildStarter::Session { parent: started, .. } if started == parent)
            })
    }

    /// Records what session control heard of the session at `address`, if
    /// it is a remote child; what it did not hear stays as it was.
    pub(crate) fn heard(&self, address: &SessionAddress, heard: Heard) {
        let mut children = self.lock();
        let Some(child) = children.iter_mut().find(|child| child.address == *address) else {
            return;
        };
        let before = child.clone();
        if let Some(machine) = heard.machine {
            child.machine = machine;
        }
        // A queued notice can refer to a turn older than the live snapshot.
        if child.job.is_none() && heard.title.is_some() {
            child.title = heard.title;
        }
        if child.job.is_none() && heard.state.is_some() {
            child.state = heard.state;
        }
        if *child == before {
            return;
        }
        child.updated_at = unix_ms() / 1000;
        drop(children);
        self.0.changed.send_replace(());
        self.save();
    }

    /// Marks each remote child on machine `machine` detached, as the two
    /// machines were just unlinked: those newly marked.
    pub(crate) fn detach(&self, machine: &DaemonId) -> Vec<RemoteChild> {
        let mut children = self.lock();
        let now = unix_ms() / 1000;
        let detached: Vec<RemoteChild> = children
            .iter_mut()
            .filter(|child| child.address.machine == *machine && child.detached_since.is_none())
            .map(|child| {
                child.detached_since = Some(now);
                child.job = None;
                child.clone()
            })
            .collect();
        if !detached.is_empty() {
            drop(children);
            self.0.changed.send_replace(());
            self.save();
        }
        detached
    }

    /// The remote children, as `rho/session/list_detailed` lists them, the
    /// most recently heard of first: those sessions here started, only
    /// those whose starting session works in `cwd` when one is given, and
    /// those holders started, only when none is, as they work in no
    /// workspace here.
    pub(crate) fn listed(
        &self,
        cwd: Option<&Path>,
    ) -> (Vec<RemoteSessionSummary>, Vec<HolderRemoteSession>) {
        let mut children = self.lock().clone();
        children.sort_by_key(|child| std::cmp::Reverse(child.updated_at));
        let mut by_session = Vec::new();
        let mut by_holder = Vec::new();
        for child in children {
            match child.starter {
                ChildStarter::Session {
                    parent,
                    parent_workspace,
                } if cwd.is_none_or(|cwd| parent_workspace == cwd) => {
                    let mut row = RemoteSessionSummary::new(
                        child.address,
                        child.machine,
                        parent,
                        child.cwd,
                        child.updated_at,
                    )
                    .heard(child.title, child.state)
                    .detached_since(child.detached_since);
                    row.job = child.job;
                    by_session.push(row);
                }
                ChildStarter::Holder { holder } if cwd.is_none() => {
                    let mut row = HolderRemoteSession::new(
                        child.address,
                        child.machine,
                        holder,
                        child.cwd,
                        child.updated_at,
                    )
                    .heard(child.title, child.state)
                    .detached_since(child.detached_since);
                    row.job = child.job;
                    by_holder.push(row);
                }
                ChildStarter::Session { .. } | ChildStarter::Holder { .. } => {}
            }
        }
        (by_session, by_holder)
    }

    pub(crate) fn working_for(&self, parent: &rho_sdk::SessionId) -> bool {
        self.lock().iter().any(|child| {
            child.detached_since.is_none()
                && child.job.as_ref().is_some_and(|job| job.state.in_progress())
                && matches!(&child.starter, ChildStarter::Session { parent: starter, .. } if starter.as_str() == parent.as_str())
        })
    }

    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.0.changed.subscribe()
    }

    /// Tells those who follow [`Self::changes`] that the list these rows are
    /// answered with changed.
    pub(crate) fn lists_changed(&self) {
        self.0.changed.send_replace(());
    }

    fn lock(&self) -> MutexGuard<'_, Vec<RemoteChild>> {
        self.0
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// At most one queued write behind the current one. A change after
    /// the writer takes its snapshot schedules the next one.
    fn save_followed(&self) {
        if !self
            .0
            .pending
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            let store = self.clone();
            tokio::task::spawn_blocking(move || store.save());
        }
    }

    fn save(&self) {
        let _writing = self
            .0
            .writing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.0
            .pending
            .store(false, std::sync::atomic::Ordering::Release);
        let children = self.lock().clone();
        if let Err(error) = state_file::write(&self.0.path, &children) {
            tracing::warn!(target: "rho_coding_agent::app::mesh::children",
                error = %format!("{error:#}"),
                path = %self.0.path.display(),
                "could not save the sessions this daemon's sessions started on other machines"
            );
        }
    }
}

#[cfg(test)]
#[path = "children_tests.rs"]
mod tests;
