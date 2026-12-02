//! The background work a daemon session's served tools start (see
//! `acp_tools`), delivered to the agent of another runtime that runs the
//! session: a subagent's result or notice, a process's exit, a workflow
//! run's end, and what a client did on a surface no `ui` call waited on.
//!
//! The work outlives the turn that started it, as a Rho session's does, and
//! its results reach the agent by the same rules a Rho session's turns
//! follow (see [`crate::app::background_delivery`]), rendered by the same
//! renderer:
//!
//! - As a turn starts, what waits rides ahead of its prompt, as a content
//!   block of its own ([`TurnMailbox`]), the children's informational
//!   notices with it.
//! - While the turn runs, each result is sent into it as it arrives, through
//!   the run's message inbox, which steers it into the turn in flight, or
//!   sends it as the agent's next turn once the turn ends (see
//!   `acp_runtime::driver`). A child's informational notice alone waits for
//!   a result, a request for the parent to act, or the next turn's prompt.
//! - Nothing wakes an idle session: what arrives between turns waits for
//!   the next one. No prompt waits for running work either.
//!
//! A delivery is committed only once the run delivered it: its prompt sent,
//! its steer injected, or its follow-up turn sent. One the run never
//! delivered, as when the turn ended first, is put back for the next turn.
//! The run records the delivery's cards as it delivers it, so clients see
//! them once, where the agent got the results, and a reopen replays them
//! from the agent's journal. A card loses the typed side a Rho session's
//! card keeps (the subagent's session to open), which the journal does not
//! record. Nothing is sent into a turn while a served call runs
//! ([`CallsInFlight`]): `process` `poll` or `agents` `status` may hand the
//! agent the result itself, which a delivery would then send again.
//!
//! The session settles as its turn ends, whatever runs, since nothing will
//! start a turn for it (its `SessionBackground` waits as
//! [`BackgroundWait::HoldPrompt`], which no daemon waker wakes). Its live
//! work keeps it loaded, but no result does (see
//! [`BackgroundSources::has_live_work`]).

use std::future::Future;

use crate::{
    app::{
        background_delivery::{BackgroundDelivery, BackgroundSources, Batch, HeldNotices, Notices},
        notification_delivery,
        session_runtime::BackgroundWait,
    },
    cli_runtime::parent_messages::{
        message_channel, DeliveryReceipt, ParentMessage, ParentMessageHandle, ParentMessageInbox,
    },
    display_transcript::{DisplayRow, DisplayTranscript},
    run_artifacts::AttachmentEvent,
    tools::{sdk_registry::AppToolSet, workflow_tracker::WorkflowRunTracker},
};

use super::{
    acp_tools::CallsInFlight,
    background::{SessionBackground, Sources},
};

/// How the session's background work waits: for its next turn. No daemon
/// waker wakes a session that waits so (see `awaited`), and its turns hold
/// no prompt open, since Rho's boundaries never run them.
const WAIT: BackgroundWait = BackgroundWait::HoldPrompt;

/// The work the session delivers, from the tools of `set` it is served.
/// Not the news of its pull requests: it needs a waker, which the session
/// has none of yet, and `watch_pull_request` is not served. Nor notices of
/// turns it starts in other sessions, which the tools set never holds.
fn sources(set: &AppToolSet) -> BackgroundSources<'_> {
    BackgroundSources {
        pull_requests: None,
        ..BackgroundSources::of(set)
    }
}

/// The background work of session `session_id`, from the tools of `set` it
/// is served: none without them.
pub(super) fn background(session_id: String, set: Option<&AppToolSet>) -> SessionBackground {
    let Some(set) = set else {
        return SessionBackground::of_sources(
            session_id,
            WAIT,
            Sources::default(),
            WorkflowRunTracker::new(),
        );
    };
    let sources = sources(set);
    SessionBackground::of_sources(
        session_id,
        WAIT,
        Sources {
            processes: sources.processes.cloned(),
            subagents: sources.subagents.cloned(),
            surfaces: sources.surfaces.cloned(),
            pull_requests: sources.pull_requests.cloned(),
            peers: sources.peer_sessions.cloned(),
        },
        sources.workflows.clone(),
    )
}

/// Whether work of `set`'s for session `session_id` still runs, which a
/// teardown would stop. A result no turn took does not count: nothing
/// would deliver it, so it must not keep the session loaded or a daemon
/// upgrade waiting (see [`BackgroundSources::has_live_work`]).
pub(super) fn has_live_work(session_id: &str, set: &AppToolSet) -> bool {
    sources(set).has_live_work(session_id)
}

/// Binds the delivery of session `session_id`'s work, from the tools of
/// `set` it is served, resuming the children's notices `held` the last turn
/// kept.
pub(super) fn bind(
    session_id: String,
    set: &AppToolSet,
    held: Option<HeldNotices>,
) -> BackgroundDelivery {
    BackgroundDelivery::bind(session_id, sources(set), held)
}

/// When a delivery is due.
#[derive(Clone, Copy)]
enum Moment {
    /// As the turn starts: its prompt goes anyway, so the children's
    /// informational notices ride along.
    TurnStart,
    /// While the turn runs: a result, or a child's request that the parent
    /// act.
    MidTurn,
}

/// What one turn's run takes for the session's background results: the
/// inbox the run reads them from, and those its first prompt carries.
pub(super) struct TurnMailbox {
    inbox: ParentMessageInbox,
    prompt_results: Option<ParentMessage>,
}

impl TurnMailbox {
    /// Gives `launch` the inbox, and its prompt the results that wait.
    pub(super) fn install(self, launch: &mut crate::app::agent_binding::ExternalLaunch) {
        let Self {
            inbox,
            prompt_results,
        } = self;
        *launch.parent_messages_mut() = Some(inbox);
        launch.overrides_mut().prompt_results = prompt_results;
    }
}

/// A delivery the run was given and has yet to confirm.
struct InFlight {
    batch: Batch,
    delivered: DeliveryReceipt,
}

/// The session's background delivery for one turn.
pub(super) struct TurnDelivery {
    delivery: BackgroundDelivery,
    messages: ParentMessageHandle,
    in_flight: Option<InFlight>,
    /// The served calls running, which hold back what is sent mid-turn.
    calls: CallsInFlight,
}

impl TurnDelivery {
    /// Starts delivering `delivery` into a turn whose served calls `calls`
    /// counts: the turn's side, and what its run takes, with what waits
    /// rendered for its prompt.
    pub(super) fn start(delivery: BackgroundDelivery, calls: CallsInFlight) -> (Self, TurnMailbox) {
        let (messages, inbox) = message_channel();
        let mut turn = Self {
            delivery,
            messages,
            in_flight: None,
            calls,
        };
        let prompt_results = turn.due(Moment::TurnStart).map(|(message, in_flight)| {
            turn.in_flight = Some(in_flight);
            message
        });
        (
            turn,
            TurnMailbox {
                inbox,
                prompt_results,
            },
        )
    }

    /// Sends each result into the turn as it arrives, one at a time, each
    /// committed once the run delivered it, and none while a served call
    /// runs. Returns once the run takes no more; cancel-safe, since a
    /// delivery in flight stays for [`Self::finish`].
    async fn deliver(&mut self) {
        loop {
            if let Some(in_flight) = &mut self.in_flight {
                let delivered = (&mut in_flight.delivered).await.is_ok();
                match (delivered, self.in_flight.take()) {
                    (true, Some(in_flight)) => self.commit(in_flight),
                    // The run ended without it, so it takes no more: the
                    // batch goes back for the next turn.
                    (false, _) | (true, None) => return,
                }
                continue;
            }
            // A call that hands the agent a result runs first; what it left
            // is looked at once it, and every other call, ended.
            self.calls.none().await;
            // Subscribed before the look, so a result in between still
            // wakes the wait.
            let arrived = self.delivery.arrivals();
            if let Some((message, in_flight)) = self.due(Moment::MidTurn) {
                match self.messages.send_message(message) {
                    Ok(()) => self.in_flight = Some(in_flight),
                    // The run closed its inbox as it ends: the batch goes
                    // back for the next turn.
                    Err(_) => return,
                }
                continue;
            }
            self.delivery.changed(arrived).await;
        }
    }

    /// The turn's run ended: a delivery it made is committed, one it did
    /// not is put back, and the children's notice binding is kept for the
    /// next turn.
    pub(super) fn finish(mut self) -> Option<HeldNotices> {
        if let Some(mut in_flight) = self.in_flight.take() {
            if in_flight.delivered.try_recv().is_ok() {
                self.commit(in_flight);
            }
        }
        let Self { delivery, .. } = self;
        delivery.hold()
    }

    /// The results due at `moment`, reserved and rendered as the message
    /// that delivers them; `None`, reserving nothing, when none are.
    fn due(&mut self, moment: Moment) -> Option<(ParentMessage, InFlight)> {
        let lock = notification_delivery::lock();
        let batch = self.delivery.collect(&lock);
        let due = batch.has_results()
            || match moment {
                Moment::TurnStart => self.delivery.has_notices(),
                Moment::MidTurn => self.delivery.action_requested(),
            };
        if !due {
            return None;
        }
        let (model, display) = self.delivery.render(&batch)?;
        let (message, delivered) =
            ParentMessage::hosted(framed(&model), shown(display), UNDELIVERED.to_owned());
        Some((message, InFlight { batch, delivered }))
    }

    /// The run delivered `in_flight`, with every notice that waited, since
    /// each delivery offers them all.
    fn commit(&mut self, in_flight: InFlight) {
        self.delivery.commit(in_flight.batch, Notices::Offered);
    }
}

/// Runs `run`, a turn's run, delivering `delivery` into it meanwhile, if
/// the turn has one; returns how the run ended, and the children's notice
/// binding for the next turn. Once the delivery returns, as the run takes
/// no more, the run goes on alone to its end.
pub(super) async fn alongside<T>(
    delivery: Option<TurnDelivery>,
    run: impl Future<Output = T>,
) -> (T, Option<HeldNotices>) {
    let Some(mut delivery) = delivery else {
        return (run.await, None);
    };
    tokio::pin!(run);
    let ended = tokio::select! {
        biased;
        ended = &mut run => ended,
        () = delivery.deliver() => run.await,
    };
    (ended, delivery.finish())
}

/// The results `model` rendered, as the agent reads them: what work it
/// started finished, not a request from anyone.
fn framed(model: &str) -> String {
    format!("rho delivered results of background work you started earlier with its tools (not a new task from the user - use them in your current work):\n\n{model}")
}

/// What the run says of results it never delivered.
const UNDELIVERED: &str = "acp: background results were not delivered: the run ended before its next turn; the session's next turn gets them";

/// What the run records of a delivery as it delivers it: the rows the
/// renderer gave its transcript, as the agent's journal holds them.
fn shown(display: DisplayTranscript) -> Vec<AttachmentEvent> {
    let DisplayTranscript(rows) = display;
    rows.into_iter()
        .filter_map(|row| match row {
            DisplayRow::Notification(row) => Some(AttachmentEvent::Message(Box::new(row.card))),
            DisplayRow::Notice(text) => Some(AttachmentEvent::Notice(text)),
            // A delivery renders none.
            DisplayRow::Compaction(_) => None,
        })
        .collect()
}

#[cfg(test)]
#[path = "acp_background_tests.rs"]
mod tests;
