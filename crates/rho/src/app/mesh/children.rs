//! The sessions this daemon's sessions started on linked machines through
//! session control (remote children), as this daemon last heard of them:
//! which machine and session, the session here that started it, the
//! workspace it works in there, and its title and job state as last heard.
//! `rho/session/list_detailed` lists them
//! ([`rho_protocol::SessionListDetailedResponse::remote`]), so a client
//! folds a worker on another machine under the session that started it,
//! even while that machine sleeps.
//!
//! They live in one file in the daemon's state directory, rewritten whole
//! on each change and read once as the daemon starts. A child is recorded
//! as its `new` answers and refreshed whenever session control hears of it
//! again: a `wait`, a `list` of its machine, an action's title, and each
//! notice its machine tells of it (`received.rs`). Once the two machines are
//! unlinked, it is marked detached ([`RemoteChildren::detach`]): nothing more
//! is heard of it.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use anyhow::Context;
use rho_protocol::{DaemonId, JobState, RemoteSessionSummary, SessionAddress, SessionId};
use serde::{Deserialize, Serialize};

use crate::app::pull_requests::unix_ms;

/// The file's name in the daemon's state directory.
const FILE: &str = "remote-children.json";

/// The remote children of this daemon's sessions. Cloning shares them.
#[derive(Clone)]
pub(crate) struct RemoteChildren(Arc<Inner>);

struct Inner {
    path: PathBuf,
    children: Mutex<Vec<RemoteChild>>,
}

/// One remote child, as its file keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RemoteChild {
    /// The session, on its machine.
    pub(crate) address: SessionAddress,
    /// What this machine called that machine when it last heard of it.
    pub(crate) machine: String,
    /// The session here that started it.
    pub(crate) parent: SessionId,
    /// The workspace the session here that started it works in, which a
    /// list naming a workspace filters by.
    pub(crate) parent_workspace: PathBuf,
    /// Its workspace on its machine, as it was started in.
    pub(crate) cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<JobState>,
    /// Unix seconds when this daemon last heard of it.
    pub(crate) updated_at: u64,
    /// Unix seconds since when nothing more is heard of it, as the two
    /// machines were unlinked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) detached_since: Option<u64>,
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
        let children = match read(&path) {
            Ok(children) => children,
            Err(error) => {
                tracing::warn!(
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
        }))
    }

    /// Records `child`, which a session here just started, replacing any
    /// record of the same session.
    pub(crate) fn started(&self, child: RemoteChild) {
        let mut children = self.lock();
        children.retain(|kept| kept.address != child.address);
        children.push(child);
        self.save(&children);
    }

    /// Whether `parent`, a session here, started the session at `address`.
    pub(crate) fn started_by(&self, address: &SessionAddress, parent: &SessionId) -> bool {
        self.lock()
            .iter()
            .any(|child| child.address == *address && child.parent == *parent)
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
        if heard.title.is_some() {
            child.title = heard.title;
        }
        if heard.state.is_some() {
            child.state = heard.state;
        }
        if *child == before {
            return;
        }
        child.updated_at = unix_ms() / 1000;
        self.save(&children);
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
                child.clone()
            })
            .collect();
        if !detached.is_empty() {
            self.save(&children);
        }
        detached
    }

    /// The remote children, as `rho/session/list_detailed` lists them, the
    /// most recently heard of first: only those whose starting session
    /// works in `cwd` when one is given.
    pub(crate) fn listed(&self, cwd: Option<&Path>) -> Vec<RemoteSessionSummary> {
        let children = self.lock();
        let mut listed: Vec<&RemoteChild> = children
            .iter()
            .filter(|child| cwd.is_none_or(|cwd| child.parent_workspace == cwd))
            .collect();
        listed.sort_by_key(|child| std::cmp::Reverse(child.updated_at));
        listed
            .into_iter()
            .map(|child| {
                RemoteSessionSummary::new(
                    child.address.clone(),
                    &child.machine,
                    child.parent.clone(),
                    child.cwd.clone(),
                    child.updated_at,
                )
                .heard(child.title.clone(), child.state)
                .detached_since(child.detached_since)
            })
            .collect()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<RemoteChild>> {
        self.0
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes `children` to the file, under their lock, so writes land in
    /// order; one that fails is logged and holds in memory only.
    fn save(&self, children: &[RemoteChild]) {
        if let Err(error) = write(&self.0.path, children) {
            tracing::warn!(
                error = %format!("{error:#}"),
                path = %self.0.path.display(),
                "could not save the sessions this daemon's sessions started on other machines"
            );
        }
    }
}

fn read(path: &Path) -> anyhow::Result<Vec<RemoteChild>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("not a list of remote sessions"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

fn write(path: &Path, children: &[RemoteChild]) -> anyhow::Result<()> {
    let dir = path.parent().context("the file has no directory")?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut staged, children)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}

#[cfg(test)]
#[path = "children_tests.rs"]
mod tests;
