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

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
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
use registry::Snapshot;

pub(in crate::app) struct SharedStore {
    machine: DaemonId,
    path: PathBuf,
    config: Arc<ConfigStore>,
    // A byte-for-byte copy of a home also copies the enrollment. Two
    // daemon runs must not advance the same sequence of counts.
    incarnation: Uuid,
    authorize: incoming::Authorize,
    #[cfg(test)]
    test_auths: Option<Vec<String>>,
    lock: Mutex<()>,
}

#[derive(Default, Deserialize, Serialize)]
struct State {
    machine: Option<DaemonId>,
    active: Option<Active>,
    stops: Vec<SharedStopRequest>,
}

#[derive(Deserialize, Serialize)]
struct Active {
    writer: SharedWriter,
    started: u64,
    #[serde(default)]
    peers: BTreeMap<DaemonId, SharedWriter>,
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
    before: Option<SharedValue>,
    intent: Option<Applied>,
    pending: Option<SharedStatus>,
    // Consent is local to the sole record. Replacing it or observing a
    // different local value invalidates the approval.
    approved: Option<SharedLocal>,
    #[serde(default)]
    unfinished: bool,
}

#[derive(Deserialize, Serialize)]
struct Applied {
    value: SharedValue,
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

    async fn view(
        &self,
        snapshot: &Snapshot,
        store: &SharedStore,
    ) -> Result<SharedSetup, RpcError> {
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
                items.insert(key.clone(), item.view(key, snapshot.values.get(key)));
            }
        }
        let mut view = SharedSetup::new(
            self.active.as_ref().map(|a| a.writer.clone()),
            items.into_values().collect(),
        );
        if let Some(active) = &self.active {
            view.can_undo = active.can_undo();
            if !active.peers.is_empty() {
                let trusted = store
                    .trusted(active.peers.keys().cloned().collect())
                    .await?;
                view.machines.extend(
                    active
                        .peers
                        .values()
                        .filter(|p| trusted.contains(&p.machine))
                        .cloned(),
                );
            }
        }
        Ok(view)
    }
}

impl SharedStore {
    pub(super) fn new(dir: &Path, machine: DaemonId, config: Arc<ConfigStore>) -> Self {
        Self {
            path: dir.join("shared-setup.json"),
            machine,
            config,
            incarnation: Uuid::new_v4(),
            lock: Mutex::new(()),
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
        let mut state = self.load()?;
        let snapshot = registry::read(
            &self.config,
            state.active.as_ref().and_then(Active::recovery).as_deref(),
        )
        .await?;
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
                if item
                    .approved
                    .as_ref()
                    .is_some_and(|seen| local.is_none_or(|value| item.local(value) != *seen))
                {
                    item.approved = None;
                    recovered = true;
                }
            }
        }
        if recovered {
            self.save(&state)?;
        }
        Ok((state, snapshot))
    }

    pub(super) async fn get(&self) -> Result<SharedSetup, RpcError> {
        let _guard = self.lock.lock().await;
        let (state, snapshot) = self.read().await?;
        let retry: Vec<_> = state
            .active
            .iter()
            .flat_map(|a| &a.items)
            .filter(|(key, item)| item.should_reconsider(snapshot.values.get(*key)))
            .map(|(key, _)| key.clone())
            .collect();
        if retry.is_empty() {
            return state.view(&snapshot, self).await;
        }
        for key in retry {
            let (state, snapshot) = self.read().await?;
            self.reconsider(state, snapshot, key).await?;
        }
        let (state, snapshot) = self.read().await?;
        state.view(&snapshot, self).await
    }

    pub(super) async fn start(&self) -> Result<SharedSetup, RpcError> {
        let _guard = self.lock.lock().await;
        let (mut state, snapshot) = self.read().await?;
        if state.active.is_none() {
            state.active = Some(Active {
                writer: SharedWriter::new(self.machine.clone(), Uuid::new_v4().to_string()),
                started: now(),
                peers: BTreeMap::new(),
                items: BTreeMap::new(),
            });
            self.save(&state)?;
        }
        state.view(&snapshot, self).await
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
            let mut restore = Vec::new();
            let mut restoring = Vec::new();
            for (key, item) in &active.items {
                if item.blocked() {
                    response.skipped.push(key.clone());
                    continue;
                }
                let Some(before) = &item.before else { continue };
                let current = snapshot.values.get(key);
                if current == Some(before) {
                    continue;
                }
                let unchanged = item
                    .intent
                    .as_ref()
                    .filter(|i| Some(&i.value) == current)
                    .or(item.applied.as_ref())
                    .is_some_and(|last| !last.pinned && Some(&last.value) == current);
                if unchanged && snapshot.check(key, before).is_ok() {
                    restore.extend_from_slice(before);
                    restoring.push(key.clone());
                } else {
                    response.skipped.push(key.clone());
                }
            }
            if !restore.is_empty() {
                match snapshot
                    .write_checked(&self.config, &restore, active.recovery().as_deref())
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
