//! One machine's shared setup. The file lock in ConfigStore protects
//! config.toml; this lock orders the decisions about what may replace it.

mod apply;
#[cfg(test)]
#[path = "approval_tests.rs"]
mod approval_tests;
mod incoming;
mod records;
mod registry;
#[cfg(test)]
#[path = "saving_tests.rs"]
pub(super) mod saving_tests;
#[cfg(test)]
#[path = "shared_setup_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "undo_tests.rs"]
mod undo_tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::{SystemTime, UNIX_EPOCH},
};

use rho_protocol::{methods::*, ErrorCode, RpcError};
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex};
use uuid::Uuid;

use super::{
    auth,
    settings::{ConfigStore, SnapshotError as ReadError, WriteOutcome},
};
use crate::app::mesh::state_file;
pub(in crate::app) use incoming::{Came, Offer};
use registry::{Before, Lines, Snapshot};

pub(in crate::app) struct SharedStore {
    machine: DaemonId,
    path: PathBuf,
    config: Arc<ConfigStore>,
    // A byte-for-byte copy of a home also copies the enrollment. Two
    // daemon runs must not advance the same sequence of counts.
    incarnation: Uuid,
    linked: incoming::AskLinks,
    authorize: incoming::AskLinks,
    #[cfg(test)]
    test_auths: Option<Vec<String>>,
    /// Orders every step below, and holds what each linked machine told of
    /// itself.
    lock: Mutex<BTreeMap<DaemonId, incoming::Told>>,
    /// The machine of each connection to one whose rho can't share
    /// ([`Self::outdated`]).
    outdated: StdMutex<Vec<DaemonId>>,
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    machine: Option<DaemonId>,
    active: Option<Active>,
    /// The linked machines that last said they share, whether or not this
    /// one does, and whether their settings arrived since this one last
    /// started to share.
    peers: BTreeMap<DaemonId, SharedMachine>,
    stops: Vec<SharedStopRequest>,
}

#[derive(Deserialize, Serialize)]
struct Active {
    writer: SharedWriter,
    started: u64,
    items: BTreeMap<SettingKey, Item>,
}

impl Active {
    fn recovery(&self) -> Option<String> {
        let mut messages: Vec<_> = self
            .items
            .values()
            .filter_map(|item| match &item.pending {
                Some(SharedStatus::Invalid { message }) if item.blocked() => Some(message.as_str()),
                _ => None,
            })
            .collect();
        messages.sort_unstable();
        messages.dedup();
        match messages.as_slice() {
            [] => None,
            [one] => Some((*one).to_owned()),
            _ => Some(format!(
                "Compare all saved copies before restoring config.toml:\n{}",
                messages.join("\n")
            )),
        }
    }

    fn can_undo(&self) -> bool {
        // The same seven-day window as the one-time copy.
        now().saturating_sub(self.started) <= 7 * 24 * 60 * 60
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Item {
    records: Vec<SharedRecord>,
    applied: Option<Applied>,
    before: Option<Before>,
    intent: Option<Applied>,
    pending: Option<SharedStatus>,
    // Cleared whenever the set of records changes, but not for a shorter route.
    approved: Option<(SharedLocal, Vec<SharedEffect>)>,
    #[serde(default)]
    unanswered: bool,
    #[serde(default)]
    unfinished: bool,
}

#[derive(Deserialize, Serialize)]
struct Applied {
    value: SharedValue,
    /// What writing it leaves in config.toml.
    lines: Lines,
    revision: String,
    pinned: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn conflict() -> RpcError {
    RpcError::new(
        ErrorCode::ConfigConflict,
        "Settings changed. Read them again.",
    )
}

fn invalid(message: &str) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

fn storage_error(error: anyhow::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("Could not access the shared setup: {error}"),
    )
}

impl State {
    fn active(&mut self, writer: &SharedWriter) -> Result<&mut Active, RpcError> {
        self.active
            .as_mut()
            .filter(|a| a.writer == *writer)
            .ok_or_else(conflict)
    }

    /// What a person sees of this, with config.toml as it was `read`, what
    /// each linked machine `told` of itself, and those connected whose rho
    /// is `outdated`.
    fn view(
        &self,
        read: &Result<Snapshot, ReadError>,
        told: &BTreeMap<DaemonId, incoming::Told>,
        mut outdated: BTreeSet<DaemonId>,
    ) -> SharedSetup {
        let mut view = SharedSetup::new(self.active.as_ref().map(|a| a.writer.clone()), Vec::new());
        view.settings = match read {
            Ok(snapshot) => SharedSettings::Available {
                items: self.items(snapshot),
            },
            Err(error) => SharedSettings::Unavailable {
                reason: self.unavailable(error),
            },
        };
        view.can_undo = self.active.as_ref().is_some_and(Active::can_undo);
        view.machines.extend(self.peers.values().map(|peer| {
            let received = peer.received && self.active.is_some();
            SharedMachine::new(peer.writer.clone(), received)
        }));
        view.not_syncing = (told.iter())
            .filter(|(_, told)| told.said_no())
            .map(|(id, _)| id.clone())
            .collect();
        // One that shared before it went back to an older rho still does, by
        // its own state, and only as one that shares can it be stopped.
        outdated.retain(|id| !self.peers.contains_key(id) && !view.not_syncing.contains(id));
        view.needs_update = outdated.into_iter().collect();
        view
    }

    fn items(&self, snapshot: &Snapshot) -> Vec<SharedItem> {
        let mut items: BTreeMap<_, _> = snapshot
            .values
            .iter()
            .map(|(key, value)| {
                let local = SharedLocal::new(value.clone(), /*revision*/ None);
                (
                    key.clone(),
                    SharedItem::new(key.clone(), Some(local), Vec::new(), SharedStatus::Separate),
                )
            })
            .collect();
        if let Some(active) = &self.active {
            for (key, item) in &active.items {
                items.insert(key.clone(), item.view(key, Some(snapshot)));
            }
        }
        items.into_values().collect()
    }

    /// Why a read of config.toml that failed with `error` shows no settings.
    fn unavailable(&self, error: &ReadError) -> SharedUnavailable {
        let error = match error {
            ReadError::StillSaving(_) => return SharedUnavailable::Saving,
            ReadError::Other(error) => error,
        };
        let message = error.message.clone();
        let displaced = error.error_code() == Some(ErrorCode::ConfigConflict)
            && self.active.as_ref().and_then(Active::recovery).is_some();
        if displaced {
            SharedUnavailable::Displaced { message }
        } else {
            SharedUnavailable::Unreadable { message }
        }
    }
}

impl SharedStore {
    pub(super) fn new(dir: &Path, machine: DaemonId, config: Arc<ConfigStore>) -> Self {
        Self {
            path: dir.join("shared-setup.json"),
            machine,
            config,
            incarnation: Uuid::new_v4(),
            lock: Mutex::default(),
            outdated: StdMutex::default(),
            linked: incoming::linked,
            authorize: incoming::authorize,
            #[cfg(test)]
            test_auths: None,
        }
    }

    pub(in crate::app) fn changed(&self) -> watch::Receiver<()> {
        self.config.shared_changed.subscribe()
    }

    fn load(&self) -> Result<State, RpcError> {
        let state: State = state_file::read(&self.path, "a shared setup").map_err(storage_error)?;
        // A copied home with a new daemon identity has not joined.
        if state.machine.as_ref() != Some(&self.machine) {
            return Ok(State {
                machine: Some(self.machine.clone()),
                ..State::default()
            });
        }
        Ok(state)
    }

    fn save(&self, state: &State) -> Result<(), RpcError> {
        state_file::write(&self.path, state).map_err(storage_error)?;
        self.config.shared_changed.send_replace(());
        Ok(())
    }

    async fn read(&self) -> Result<(State, Snapshot), ReadError> {
        let (state, snapshot) = self.look().await?;
        Ok((state, snapshot?))
    }

    /// What is held here, and config.toml or why it can't be read now.
    async fn look(&self) -> Result<(State, Result<Snapshot, ReadError>), RpcError> {
        let mut state = self.load()?;
        let recovery = state.active.as_ref().and_then(Active::recovery);
        let snapshot = match registry::read(&self.config, recovery.as_deref()).await {
            Ok(snapshot) => snapshot,
            Err(error) => return Ok((state, Err(error))),
        };
        #[cfg(test)]
        if let Some(auths) = &self.test_auths {
            snapshot.auths.set(auths.clone()).unwrap();
        }
        let mut recovered = false;
        if let Some(active) = &mut state.active {
            for (key, item) in &mut active.items {
                let local = snapshot.values.get(key);
                recovered |= item.intent.is_some();
                item.recover(local);
                recovered |= item.revoke_stale_approval(local, &snapshot);
            }
        }
        if recovered {
            self.save(&state)?;
        }
        Ok((state, Ok(snapshot)))
    }

    /// Answers without config.toml too: a person must be able to see that
    /// this machine shares, and stop it, while that file can't be read.
    pub(super) async fn get(&self) -> Result<SharedSetup, RpcError> {
        let told = self.lock.lock().await;
        let (mut state, mut read) = self.look().await?;
        let retry: Vec<_> = match &read {
            Ok(snapshot) => (state.active.iter())
                .flat_map(|a| &a.items)
                .filter(|(key, item)| item.should_reconsider(snapshot.values.get(*key)))
                .map(|(key, _)| key.clone())
                .collect(),
            Err(_) => Vec::new(),
        };
        for key in retry {
            // Each look can wait for a file being saved, so the first that
            // can't read it is the last.
            if read.is_err() {
                break;
            }
            let tried = self.reconsider(state, read?, key.clone()).await;
            (state, read) = self.look().await?;
            if let Err(why) = tried {
                tracing::warn!(item = key.as_str(), why = %why.message, "could not apply a shared setting that waits here");
                break;
            }
        }
        Ok(state.view(&read, &told, self.outdated_now()))
    }

    pub(super) async fn start(&self) -> Result<SharedSetup, RpcError> {
        let told = self.lock.lock().await;
        let (mut state, snapshot) = self.read().await?;
        if state.active.is_none() {
            for peer in state.peers.values_mut() {
                peer.received = false;
            }
            state.active = Some(Active {
                writer: SharedWriter::new(self.machine.clone(), Uuid::new_v4().to_string()),
                started: now(),
                items: BTreeMap::new(),
            });
            self.save(&state)?;
        }
        Ok(state.view(&Ok(snapshot), &told, self.outdated_now()))
    }

    pub(super) async fn stop(
        &self,
        params: SharedStopParams,
    ) -> Result<SharedStopResponse, RpcError> {
        let _guard = self.lock.lock().await;
        let mut state = self.load()?;
        let active = state.active(&params.writer)?;
        let mut response = SharedStopResponse::default();
        if params.undo {
            if !active.can_undo() {
                return Err(invalid("Undo is available for seven days"));
            }
            // One snapshot and one write: a save in progress refuses the
            // whole undo, leaving sharing on and the restoration retryable.
            let snapshot = registry::read(&self.config, active.recovery().as_deref()).await?;
            let mut next = snapshot.setup();
            let mut restoring = Vec::new();
            let mut items: Vec<_> = active.items.iter().collect();
            // A classifier may take what it leaves out from this one.
            items.sort_by_key(|(key, _)| key.as_str() != CONVERSATION_MODEL);
            for (key, item) in items {
                if item.blocked() {
                    response.skipped.push(key.clone());
                    continue;
                }
                let Some(before) = &item.before else { continue };
                let current = snapshot.lines_now(before);
                if current == before.lines {
                    continue;
                }
                let restored = (item.untouched(&current))
                    .then(|| snapshot.restore(&next, before))
                    .flatten();
                if let Some(setup) = restored {
                    next = setup;
                    restoring.push(key.clone());
                } else {
                    response.skipped.push(key.clone());
                }
            }
            if !restoring.is_empty() {
                match snapshot
                    .write(&self.config, &next.0, active.recovery().as_deref())
                    .await?
                {
                    WriteOutcome::Saved => {}
                    WriteOutcome::Stranded(error) => {
                        for key in restoring {
                            active
                                .items
                                .get_mut(&key)
                                .unwrap()
                                .stranded(error.message.clone());
                        }
                        self.save(&state)?;
                        return Err(error);
                    }
                }
            }
        }
        state.active = None;
        for writer in params.stop_others {
            if writer.machine != self.machine && !state.stops.iter().any(|s| s.target == writer) {
                state.stops.push(SharedStopRequest::new(writer));
            }
        }
        self.save(&state)?;
        Ok(response)
    }
}
