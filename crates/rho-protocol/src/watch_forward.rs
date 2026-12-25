//! A connection's watch forwarders: one per state the connection read and
//! so subscribed to, which writes a notification whenever that state
//! changes. A settings namespace read with `rho/config/get` sends
//! `rho/config/changed`; the models read with `rho/model/list` send
//! `rho/model/changed`; the jobs listed with `rho/job/list` and `follow`
//! send `rho/job/changed`; the triggers read with `rho/triggers/list` send
//! `rho/triggers/changed`; the bot read with `rho/bot/get` sends
//! `rho/bot/changed`. Shared settings send only an invalidation,
//! `rho/shared/changed`, after `rho/shared/get`.
//!
//! For whole states published into a watch, a forwarder compares
//! each state it sees with the last one it sent and sends what differs, so
//! coalescing two quick writes never loses a change, and there is no
//! backlog to size: whatever changed since the last notification is in the
//! next one.
//!
//! Ordering follows the session forwarders' rule (see the parent module): a
//! forwarder queues a notification only while it is its state's current
//! one, so the response to a repeated read follows every notification of
//! the forwarder it replaced.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use tokio::{sync::watch, task::AbortHandle};

use super::{notification, Forwarders};
use crate::{
    jsonrpc,
    methods::{
        BotChangedNotification, BotState, ConfigChangedNotification, ConfigChangedParams,
        ConfigGetResponse, ConfigNamespace, FinishedJobs, JobChangedNotification, JobChangedParams,
        JobListResponse, ModelChangedNotification, ModelList, SharedChangedNotification,
        SharedChangedParams, TriggerList, TriggersChangedNotification,
    },
    server_bot::BotWatch,
    server_outbox::{Outbox, Outgoing},
    server_triggers::TriggerWatch,
};

/// The daemon's state of one settings namespace, published whole each time
/// it changes. [`crate::SettingsService::get_config`] returns one; the
/// connection answers with its current state, then sends each later state's
/// changed entries as a `rho/config/changed` notification.
pub struct ConfigWatch(watch::Receiver<Arc<ConfigGetResponse>>);

impl ConfigWatch {
    pub fn new(receiver: watch::Receiver<Arc<ConfigGetResponse>>) -> Self {
        Self(receiver)
    }
}

/// The models one client may pick, published whole each time they change.
/// [`crate::SettingsService::list_models`] returns one; the connection
/// answers with its current list, then sends each later list that differs
/// as a `rho/model/changed` notification.
pub struct ModelWatch(watch::Receiver<Arc<ModelList>>);

impl ModelWatch {
    pub fn new(receiver: watch::Receiver<Arc<ModelList>>) -> Self {
        Self(receiver)
    }
}

/// Every job the daemon keeps, published whole each time one changes.
/// [`crate::Service::watch_jobs`] returns one; the connection answers with
/// the jobs the query lists, then sends what changed of them as a
/// `rho/job/changed` notification.
pub struct JobWatch(watch::Receiver<Arc<JobListResponse>>);

impl JobWatch {
    pub fn new(receiver: watch::Receiver<Arc<JobListResponse>>) -> Self {
        Self(receiver)
    }
}

/// A state a connection watches; reading it again replaces its forwarder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Watched {
    Config(ConfigNamespace),
    Models,
    Shared,
    Jobs,
    Triggers,
    Bot,
}

/// A watched state's current forwarder.
pub(super) struct WatchCurrent {
    id: u64,
    task: AbortHandle,
}

/// One forwarder of a watched state: it stays current until a later read
/// of the state replaces it.
struct Slot {
    watched: Watched,
    id: u64,
}

impl Forwarders {
    /// The snapshot was read separately. Leave any change since the
    /// subscription unseen so it is forwarded after the answer.
    pub(crate) fn watch_shared(
        self: &Arc<Self>,
        receiver: watch::Receiver<()>,
        outbox: Outbox,
        answer: impl FnOnce(),
    ) {
        self.install_watch(
            Watched::Shared,
            receiver,
            outbox,
            |_| answer(),
            |_, _| {
                Some(
                    notification::<SharedChangedNotification>(&SharedChangedParams::default())
                        .expect("shared change notifications are empty"),
                )
            },
        );
    }

    /// Answers a `rho/config/get` with `watch`'s current state through
    /// `answer`, then forwards its later states' changed entries, replacing
    /// the namespace's earlier forwarder. Once the connection has ended, it
    /// only answers.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime.
    pub(crate) fn watch_config(
        self: &Arc<Self>,
        namespace: ConfigNamespace,
        ConfigWatch(receiver): ConfigWatch,
        outbox: Outbox,
        answer: impl FnOnce(&ConfigGetResponse),
    ) {
        let watched = Watched::Config(namespace.clone());
        self.watch(watched, receiver, outbox, answer, move |sent, next| {
            config_changes(&namespace, sent, next)
        });
    }

    /// Answers a `rho/model/list` with `watch`'s current list through
    /// `answer`, then forwards each later list that differs, replacing the
    /// connection's earlier model forwarder. Once the connection has ended,
    /// it only answers.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime.
    pub(crate) fn watch_models(
        self: &Arc<Self>,
        ModelWatch(receiver): ModelWatch,
        outbox: Outbox,
        answer: impl FnOnce(&ModelList),
    ) {
        self.watch(Watched::Models, receiver, outbox, answer, |sent, next| {
            (sent != next).then(|| {
                notification::<ModelChangedNotification>(next)
                    .expect("model notifications hold only JSON data")
            })
        });
    }

    /// Answers a `rho/triggers/list` with `watch`'s current list through
    /// `answer`, then forwards each later list that differs, as
    /// [`Self::watch_models`] does.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime.
    pub(crate) fn watch_triggers(
        self: &Arc<Self>,
        TriggerWatch(receiver): TriggerWatch,
        outbox: Outbox,
        answer: impl FnOnce(&TriggerList),
    ) {
        self.watch(Watched::Triggers, receiver, outbox, answer, |sent, next| {
            (sent != next).then(|| {
                notification::<TriggersChangedNotification>(next)
                    .expect("trigger notifications hold only JSON data")
            })
        });
    }

    /// Answers a `rho/bot/get` with `watch`'s current state through
    /// `answer`, then forwards each later one that differs, as
    /// [`Self::watch_models`] does.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime.
    pub(crate) fn watch_bot(
        self: &Arc<Self>,
        BotWatch(receiver): BotWatch,
        outbox: Outbox,
        answer: impl FnOnce(&BotState),
    ) {
        self.watch(Watched::Bot, receiver, outbox, answer, |sent, next| {
            (sent != next).then(|| {
                notification::<BotChangedNotification>(next)
                    .expect("bot notifications hold only JSON data")
            })
        });
    }

    /// Answers a followed `rho/job/list` with `watch`'s current jobs
    /// through `answer`, then forwards what changed of the jobs `finished`
    /// lists, replacing the connection's earlier job forwarder. Once the
    /// connection has ended, it only answers.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime.
    pub(crate) fn watch_jobs(
        self: &Arc<Self>,
        JobWatch(receiver): JobWatch,
        finished: FinishedJobs,
        outbox: Outbox,
        answer: impl FnOnce(&JobListResponse),
    ) {
        self.watch(
            Watched::Jobs,
            receiver,
            outbox,
            answer,
            move |sent, next| {
                let changed = job_changes(finished, sent, next);
                (!changed.is_empty()).then(|| {
                    notification::<JobChangedNotification>(&changed)
                        .expect("job notifications hold only JSON data")
                })
            },
        );
    }

    /// Answers with `receiver`'s current state, then forwards what
    /// `changes` makes of each later one, replacing `watched`'s earlier
    /// forwarder.
    fn watch<T: Send + Sync + 'static>(
        self: &Arc<Self>,
        watched: Watched,
        receiver: watch::Receiver<Arc<T>>,
        outbox: Outbox,
        answer: impl FnOnce(&T),
        changes: impl Fn(&T, &T) -> Option<jsonrpc::Notification> + Send + 'static,
    ) {
        self.install_watch(
            watched,
            receiver,
            outbox,
            |receiver| {
                let sent = Arc::clone(&receiver.borrow_and_update());
                answer(&sent);
                sent
            },
            move |sent, next| changes(sent, next),
        );
    }

    fn install_watch<T: Clone + Send + Sync + 'static>(
        self: &Arc<Self>,
        watched: Watched,
        mut receiver: watch::Receiver<T>,
        outbox: Outbox,
        answer: impl FnOnce(&mut watch::Receiver<T>) -> T,
        changes: impl Fn(&T, &T) -> Option<jsonrpc::Notification> + Send + 'static,
    ) {
        let mut table = self.lock();
        let sent = answer(&mut receiver);
        if !table.open {
            return;
        }
        while table.tasks.try_join_next().is_some() {}
        let id = table.next_id;
        table.next_id += 1;
        let slot = Slot {
            watched: watched.clone(),
            id,
        };
        let task = table.tasks.spawn(forward_watched(
            Arc::clone(self),
            outbox,
            slot,
            receiver,
            sent,
            changes,
            self.ending.subscribe(),
        ));
        if let Some(replaced) = table.watched.insert(watched, WatchCurrent { id, task }) {
            replaced.task.abort();
        }
    }

    /// Queues `message` while `slot` is its state's current forwarder;
    /// false once it is not, or the writer is gone.
    async fn send_watched(
        &self,
        slot: &Slot,
        message: jsonrpc::Notification,
        outbox: &Outbox,
    ) -> bool {
        // Never closed, so acquiring fails only if that changes.
        let Ok(permit) = Arc::clone(&self.queue).acquire_owned().await else {
            return false;
        };
        let table = self.lock();
        table.is_current_watch(slot) && outbox.send(Outgoing::Notification(message, permit)).is_ok()
    }

    /// Forgets `slot` once its forwarder has finished, unless it was
    /// replaced.
    fn finish_watched(&self, slot: &Slot) {
        let mut table = self.lock();
        if table.is_current_watch(slot) {
            table.watched.remove(&slot.watched);
        }
    }
}

impl super::Table {
    fn is_current_watch(&self, slot: &Slot) -> bool {
        self.watched
            .get(&slot.watched)
            .is_some_and(|current| current.id == slot.id)
    }
}

/// Sends what `changes` makes of each state `receiver` publishes after
/// `sent`, until the publisher is gone or the connection ends.
async fn forward_watched<T: Clone>(
    forwarders: Arc<Forwarders>,
    outbox: Outbox,
    slot: Slot,
    mut receiver: watch::Receiver<T>,
    mut sent: T,
    changes: impl Fn(&T, &T) -> Option<jsonrpc::Notification>,
    mut ending: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            changed = receiver.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            // Never fails: the sender lives as long as `forwarders`.
            _ = ending.wait_for(|ending| *ending) => break,
        }
        let next = receiver.borrow_and_update().clone();
        if let Some(message) = changes(&sent, &next) {
            if !forwarders.send_watched(&slot, message, &outbox).await {
                return;
            }
        }
        sent = next;
    }
    forwarders.finish_watched(&slot);
}

/// `next` as a `rho/config/changed` for `namespace`: its revision, the
/// entries `sent` did not have, or had otherwise, and the whole error list.
/// `None` when none of them changed. A revision can move with no value
/// changing, such as an agent model's `auth`, which `values` do not carry,
/// and a client must still hear it to write at it.
fn config_changes(
    namespace: &ConfigNamespace,
    sent: &ConfigGetResponse,
    next: &ConfigGetResponse,
) -> Option<jsonrpc::Notification> {
    let values: BTreeMap<_, _> = next
        .values
        .iter()
        .filter(|(key, entry)| sent.values.get(*key) != Some(*entry))
        .map(|(key, entry)| (key.clone(), entry.clone()))
        .collect();
    if values.is_empty() && next.errors == sent.errors && next.revision == sent.revision {
        return None;
    }
    let params = ConfigChangedParams {
        namespace: namespace.clone(),
        revision: next.revision.clone(),
        values,
        errors: next.errors.clone(),
    };
    Some(
        notification::<ConfigChangedNotification>(&params)
            .expect("config notifications hold only JSON data"),
    )
}

/// What changed from `sent` to `next` of the jobs `finished` lists: each
/// job that is new or differs and is listed in either, so a listed job
/// that finishes is sent once more, and each job listed in `sent` that
/// `next` no longer has.
fn job_changes(
    finished: FinishedJobs,
    sent: &JobListResponse,
    next: &JobListResponse,
) -> JobChangedParams {
    let before: HashMap<_, _> = sent.jobs.iter().map(|job| (&job.id, job)).collect();
    let jobs = next
        .jobs
        .iter()
        .filter(|job| {
            let was = before.get(&job.id).copied();
            was != Some(*job) && (finished.lists(job) || was.is_some_and(|was| finished.lists(was)))
        })
        .cloned()
        .collect();
    let kept: HashSet<_> = next.jobs.iter().map(|job| &job.id).collect();
    let removed = sent
        .jobs
        .iter()
        .filter(|job| finished.lists(job) && !kept.contains(&job.id))
        .map(|job| job.id.clone())
        .collect();
    JobChangedParams::new(jobs, removed)
}

#[cfg(test)]
#[path = "watch_forward_tests.rs"]
mod tests;
