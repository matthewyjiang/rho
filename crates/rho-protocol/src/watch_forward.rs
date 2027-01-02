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
//! next one. A client that counts the time of running turns itself hears of
//! a job not at all while only that time passes (`job_forward.rs`).
//!
//! Ordering follows the session forwarders' rule (see the parent module): a
//! forwarder queues a notification only while it is its state's current
//! one, so the response to a repeated read follows every notification of
//! the forwarder it replaced.

#[path = "job_forward.rs"]
mod jobs;

pub use jobs::{BuiltJobs, JobWatch};

use std::{collections::BTreeMap, sync::Arc};

use tokio::{sync::watch, task::AbortHandle};

use self::jobs::{job_changes, Published, TurnClocks};
use super::{notification, Forwarders};
use crate::{
    jsonrpc,
    methods::{
        BotChangedNotification, BotState, ConfigChangedNotification, ConfigChangedParams,
        ConfigGetResponse, ConfigNamespace, JobChangedNotification, JobChangedParams,
        JobListParams, JobListResponse, JobSummary, ModelChangedNotification, ModelList,
        SharedChangedNotification, SharedChangedParams, TriggerList, TriggersChangedNotification,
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

/// A state a connection watches; reading it again replaces its forwarder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Watched {
    Config(ConfigNamespace),
    Models,
    Shared,
    Jobs,
    RemoteSessions,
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
            |&()| (),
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

    /// Answers a `rho/job/list` that follows, `query`, with `watch`'s
    /// current jobs through `answer`, then forwards what changed of the
    /// jobs it lists, replacing the connection's earlier job forwarder.
    /// Once the connection has ended, it only answers.
    ///
    /// # Panics
    ///
    /// Outside a Tokio runtime.
    pub(crate) fn watch_jobs(
        self: &Arc<Self>,
        JobWatch(published, remote): JobWatch,
        query: JobListParams,
        outbox: Outbox,
        visible: Option<impl Fn(&JobSummary) -> bool + Send + 'static>,
        answer: impl FnOnce(&JobListResponse),
    ) {
        let local = visible.is_none();
        // Project before diffing. Even if visibility changes, the previous
        // list must be exactly the one this connection was allowed to see.
        let project = move |list: &JobListResponse| {
            visible.as_ref().map(|shows| JobListResponse {
                jobs: list.jobs.iter().filter(|job| shows(job)).cloned().collect(),
            })
        };
        let finished = query.finished_jobs();
        let notice = |changed: JobChangedParams| {
            (!changed.is_empty()).then(|| {
                notification::<JobChangedNotification>(&changed)
                    .expect("job notifications hold only JSON data")
            })
        };
        if let (true, Some(receiver)) = (local, remote) {
            self.install_watch(
                Watched::RemoteSessions,
                receiver,
                outbox.clone(),
                |&()| (),
                |_| (),
                |_, _| {
                    Some(
                        notification::<crate::methods::RemoteSessionsChangedNotification>(
                            &crate::RemoteSessionsChangedParams::default(),
                        )
                        .expect("remote change notifications are empty"),
                    )
                },
            );
        }
        match published {
            Published::Undated(receiver) => {
                self.install_watch(
                    Watched::Jobs,
                    receiver,
                    outbox,
                    move |list| project(list).map_or_else(|| Arc::clone(list), Arc::new),
                    |list| answer(list),
                    move |sent, next| notice(job_changes(finished, sent, next, PartialEq::eq)),
                );
            }
            Published::Built(receiver) => {
                // Of the first list `changes` compares with, the answer's.
                let mut clocks = None;
                self.install_watch(
                    Watched::Jobs,
                    receiver,
                    outbox,
                    move |built| {
                        project(&built.list).map_or_else(
                            || Arc::clone(built),
                            |list| Arc::new(BuiltJobs::new(list, built.at)),
                        )
                    },
                    |built| answer(&built.list),
                    move |sent, next| {
                        notice(if query.counts_turn_time {
                            clocks
                                .get_or_insert_with(|| TurnClocks::of(sent))
                                .changes(finished, sent, next)
                        } else {
                            job_changes(finished, &sent.list, &next.list, PartialEq::eq)
                        })
                    },
                );
            }
        }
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
        mut changes: impl FnMut(&T, &T) -> Option<jsonrpc::Notification> + Send + 'static,
    ) {
        self.install_watch(
            watched,
            receiver,
            outbox,
            Arc::clone,
            |sent| answer(sent),
            move |sent, next| changes(sent, next),
        );
    }

    fn install_watch<T: Clone + Send + Sync + 'static>(
        self: &Arc<Self>,
        watched: Watched,
        receiver: watch::Receiver<T>,
        outbox: Outbox,
        project: impl Fn(&T) -> T + Send + 'static,
        answer: impl FnOnce(&T),
        changes: impl FnMut(&T, &T) -> Option<jsonrpc::Notification> + Send + 'static,
    ) {
        let mut table = self.lock();
        let initial = receiver.borrow().clone();
        let sent = project(&initial);
        answer(&sent);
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
            project,
            changes,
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
    project: impl Fn(&T) -> T,
    mut changes: impl FnMut(&T, &T) -> Option<jsonrpc::Notification>,
) {
    let mut ending = forwarders.ending.subscribe();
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
        let published = receiver.borrow_and_update().clone();
        let next = project(&published);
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
