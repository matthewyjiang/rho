//! How a turn shows itself to the session's clients and its job.

use std::{future::Future, sync::Arc, time::SystemTime};

use rho_protocol as wire;
use rho_sdk::{CancellationToken, RunEvent, UserInput};
use tokio::sync::{mpsc, watch};

use super::{
    super::{
        super::jobs::TurnEnd,
        cost,
        feed::Steps,
        inputs::{Asker, Inputs},
        options::available_auths,
        prompt_keys::PromptMessage,
        queue::{Message, Owner, ReadUpTo},
        titling, LoadedSession,
    },
    failed, PromptStart, UNEXPECTED_STOP,
};
use rho_sessions::{
    app::{
        session_commands,
        session_events::FeedEvent,
        session_runtime::{
            PlanReport, SessionEvent, SessionRuntime, TitleJob, TurnControl, TurnIo, TurnView,
        },
    },
    config::Config,
    session::tree::MessageKey,
};

/// Why a turn that must wait did not accept its prompt first
/// ([`DaemonView::accept`]).
pub(in crate::app::daemon_host::sessions) enum NotAccepted {
    /// It was cancelled, or the daemon stops: it ends so.
    Cancelled,
    /// Its prompt could not be saved, which fails the turn.
    Unsaved(anyhow::Error),
}

/// Shows a session's turn to its clients and its job: the session's input
/// requests follow the turn's, and the request that sent the prompt learns
/// how the turn began.
///
/// Records the turn's end exactly once: through [`Self::end`], or, when the
/// view drops without it, as the turn task panicking, failed with
/// [`UNEXPECTED_STOP`].
pub(in crate::app::daemon_host::sessions) struct DaemonView {
    pub(in crate::app::daemon_host::sessions) session: Arc<LoadedSession>,
    /// The turn's id, which its end is told under.
    turn: wire::TurnId,
    /// Told `Began` once the turn began (see [`PromptStart::Began`]), or
    /// how the turn ended if it ends first.
    start: watch::Sender<PromptStart>,
    /// The prompt's user message, once the turn showed it.
    message: PromptMessage,
    /// Cancelled once the daemon stops, which refuses a prompt not answered
    /// yet.
    stopping: CancellationToken,
    /// The prompt the turn runs; none for a turn the daemon starts.
    prompt: Option<Arc<Message>>,
    /// Whether the prompt waited in the queue, so that no request hears how
    /// its turn began.
    waited: bool,
    /// Whether the turn's end is recorded.
    ended: bool,
    steps: Option<Steps>,
}

impl DaemonView {
    pub(in crate::app::daemon_host::sessions) fn new(
        session: Arc<LoadedSession>,
        turn: wire::TurnId,
        start: watch::Sender<PromptStart>,
        message: PromptMessage,
        stopping: CancellationToken,
    ) -> Self {
        Self {
            session,
            turn,
            start,
            message,
            stopping,
            prompt: None,
            waited: false,
            ended: false,
            steps: None,
        }
    }

    /// The turn runs `prompt`. Call before the turn begins it.
    pub(in crate::app::daemon_host::sessions) fn runs(&mut self, prompt: Arc<Message>) {
        self.waited = self.session.queue_holds(&prompt.turn);
        self.prompt = Some(prompt);
    }

    /// Runs `title`, the request for the session's name, beside the turn.
    pub(in crate::app::daemon_host::sessions) fn name_session(&self, title: TitleJob) {
        titling::spawn(&self.session, title, &self.stopping);
    }

    /// Notes the prompt's user message among `shown`, the events the turn
    /// shows as it inserts it, which the prompt's request answers with once
    /// the turn began. A steer is no prompt's.
    pub(in crate::app::daemon_host::sessions) fn inserted<'a>(
        &self,
        shown: impl IntoIterator<Item = &'a wire::SessionEvent>,
    ) {
        let prompt = shown.into_iter().find_map(|event| match event {
            wire::SessionEvent::UserMessage {
                message,
                steer: None,
                ..
            } => Some(message),
            _ => None,
        });
        if let Some(message) = prompt {
            self.message.set(message.clone());
        }
    }

    /// Shows `events`, of an agent of another runtime. The run holds only so
    /// many steers, so one it took makes way for the next.
    pub(in crate::app::daemon_host::sessions) fn publish(
        &self,
        mut events: Vec<wire::SessionEvent>,
    ) {
        let shown = self.session.name_queued(&mut events);
        self.session.feed.publish(events);
        if !shown.is_empty() {
            self.session.queued_shown(&self.turn, shown);
            self.session.join_turn();
        }
    }

    /// Tells whoever waits for the turn to begin that it began as `start`,
    /// unless they were told already.
    fn tell_start(&self, start: PromptStart) {
        self.start.send_if_modified(|told| {
            let first = *told == PromptStart::Pending;
            if first {
                *told = start;
            }
            first
        });
    }

    /// Whether the turn, about to end as `end`, began. One that ends any
    /// other way before it began ran nothing, and only the request that
    /// sent its prompt hears its end (see [`Self::finish`]).
    pub(super) fn began_by(&self, end: &TurnEnd) -> bool {
        matches!(end, TurnEnd::Completed | TurnEnd::Interrupted)
            || *self.start.borrow() != PromptStart::Pending
    }

    /// Records that the turn ended as `end`, telling clients `outcome`
    /// when there are clients to tell (`None` while the daemon stops).
    pub(in crate::app::daemon_host::sessions) fn end(
        mut self,
        outcome: Option<wire::TurnOutcome>,
        end: TurnEnd,
    ) {
        self.finish(outcome, end);
    }

    /// Tells clients the turn ended with `outcome`, if any, records it as
    /// `end`, and tells a request still waiting for the turn to begin.
    fn finish(&mut self, outcome: Option<wire::TurnOutcome>, end: TurnEnd) {
        // How the turn began, if it had not reported beginning yet. A
        // turn that completed began, and is recorded so (see `began`).
        let start = match end {
            TurnEnd::Completed => Some(PromptStart::Began),
            TurnEnd::Interrupted => None,
            TurnEnd::Cancelled | TurnEnd::TimedOut { .. } | TurnEnd::Failed(_) => {
                outcome.clone().map(PromptStart::Ended)
            }
        };
        // A turn that ended waits for nothing, and inserts nothing more.
        self.session.change_inputs(Inputs::withdraw_turn);
        self.session.retry_wait.over();
        self.message.settle();
        {
            // See `prompt`: the next turn's `running` cannot come before this.
            let mut turn = self.session.turn();
            turn.active = None;
            // A turn that ends before it began answers its prompt with that
            // end, so the session whose call sent it hears it there alone.
            // One of a message that waited has no request to answer.
            if matches!(start, Some(PromptStart::Ended(_)))
                && *self.start.borrow() == PromptStart::Pending
                && !self.waited
            {
                self.session.peer_wake.links.forget();
                self.session
                    .jobs
                    .forget_prompter(&self.session.job, &self.turn);
            }
            self.session.queue_turn_ends(&mut turn, &self.turn, &end);
            self.session.end_turn(self.turn.clone(), outcome, end);
        }
        self.ended = true;
        // Here, so a turn whose task panicked frees the watcher too.
        if let Some(wake) = &self.session.idle_wake {
            wake.turn_ended();
        }
        if let Some(keep) = &self.session.cache_warm {
            keep.turn_ended();
        }
        match start {
            Some(PromptStart::Began) => self.began(),
            Some(start @ PromptStart::Ended(_)) => {
                // Told here, its sender is owed no notice: a later daemon is to know.
                if *self.start.borrow() == PromptStart::Pending {
                    self.session.jobs.wait_saved(&self.session.job);
                }
                self.tell_start(start);
            }
            Some(PromptStart::Pending) | None => {}
        }
        self.session.look_at_queue();
    }

    /// Tells the request that sent the prompt, if it still waits, that the
    /// turn began (see [`PromptStart::Began`]), and records it on the job,
    /// so a later daemon still knows the prompt as one that ran.
    ///
    /// Nothing a turn does before this needs a client: `rho acp` reads none
    /// of the session's events while its prompt waits for this answer.
    pub(in crate::app::daemon_host::sessions) fn began(&mut self) {
        // Recorded before the request is answered, so a daemon killed right
        // after its answer still left the turn recorded as begun. The
        // registry records it once, and only on this turn.
        self.message.settle();
        let message = self.message.get();
        self.session
            .jobs
            .turn_began(&self.session.job, &self.turn, message);
        self.session.leave_queue(&self.turn);
        self.tell_start(PromptStart::Began);
    }

    /// Records that the turn began, on its job and in the session's queue,
    /// without telling the request that sent the prompt, which still waits
    /// for the message the turn inserts. For work that outlives the turn, as
    /// a workflow run: recorded before the turn starts it, a daemon that
    /// ends right after starts it no second time.
    pub(in crate::app::daemon_host::sessions) fn runs_from_now(&self) {
        self.message.saves();
        self.session
            .jobs
            .turn_began(&self.session.job, &self.turn, /*message*/ None);
        self.session.leave_queue(&self.turn);
    }

    /// Whether the turn may save its prompt, which it does right after. A
    /// stop that came before refuses the prompt; after, its request waits
    /// until the turn told it how that went, or it would send a saved prompt
    /// again.
    pub(in crate::app::daemon_host::sessions) fn may_save_prompt(&self) -> bool {
        // The turn's start is on disk before its message, or the wait for its
        // begin takes in that save too, with the message unread meanwhile.
        self.session.jobs.wait_saved(&self.session.job);
        // In this order, so a request that sees the stop sees the save too.
        self.message.saves();
        !self.stopping.is_cancelled()
    }

    /// Whether the person's prompt was accepted and the turn has yet to
    /// begin it. Not so for a message its client asked to keep, which waits
    /// again, nor for the bot's, which tells its people that nothing began.
    pub(in crate::app::daemon_host::sessions) fn owes_prompt(&self) -> bool {
        let person = |prompt: &Arc<Message>| {
            prompt.author == wire::PromptAuthor::Person
                && prompt.owner != Owner::Bot
                && !prompt.kept
        };
        !self.stopping.is_cancelled()
            && self.prompt.as_ref().is_some_and(person)
            && (self.waited || *self.start.borrow() == PromptStart::Began)
            && self.message.is_pending()
    }

    /// Saves and shows the prompt the turn owes, cut short before it ran it:
    /// its sender was told yes, and sends it no second time.
    pub(in crate::app::daemon_host::sessions) fn keep_owed(
        &mut self,
        runtime: &mut SessionRuntime,
        person: &UserInput,
        key: Option<MessageKey>,
    ) {
        let written_by = self
            .prompt
            .as_ref()
            .and_then(|prompt| prompt.written_by.clone());
        let about = self.prompt.as_ref().and_then(|prompt| prompt.about.clone());
        let is_message = about.is_some()
            || matches!(written_by, Some(wire::MessageOrigin::Discord { .. }))
            || session_commands::is_message(person, self.session.commands());
        if !self.owes_prompt() || !is_message {
            return;
        }
        match runtime.keep_prompt(person, written_by.clone(), about.clone(), key) {
            Ok(inserted) => {
                let shown = {
                    let mut live = self.session.live();
                    live.prompt(person, written_by, about);
                    live.map(&SessionEvent::MessageInserted(inserted))
                };
                self.inserted(shown.iter().map(|shown| &shown.event));
                self.session.feed.publish_conversation(shown);
                self.began();
            }
            Err(error) => {
                tracing::error!(target: "rho_coding_agent::app::daemon_host::sessions::turn::view",
                    job = %self.session.job,
                    error = format!("{error:#}"),
                    "could not save a prompt whose turn was cut short"
                )
            }
        }
    }

    /// Until the previous writer finishes, even a cancelled prompt cannot
    /// be recorded in the journal. Keep it in the saved queue instead.
    pub(in crate::app::daemon_host::sessions) fn accept_while_saving(
        &mut self,
    ) -> Result<(), NotAccepted> {
        if let Some(message) = &mut self.prompt {
            Arc::make_mut(message).kept = true;
        }
        self.accept()
    }

    /// Tells the request that sent the prompt that the turn began, though
    /// it only waits for capacity: it has run nothing, so the job does not
    /// record it begun until it does ([`Self::began`]), and its prompt waits
    /// in the session's queue, saved before the request hears yes. Once
    /// accepted, it stays so.
    ///
    /// The session that sent it is owed the turn's end, which only the job's
    /// record says: on disk before the yes too.
    ///
    /// Decided under the turn lock, so a stop either came first, and the
    /// prompt is refused, or finds it in the queue and holds it; and under
    /// the watch's lock, so the request and the turn agree on the answer.
    pub(in crate::app::daemon_host::sessions) fn accept(&mut self) -> Result<(), NotAccepted> {
        self.session.jobs.wait_saved(&self.session.job);
        let turn = self.session.turn();
        if *self.start.borrow() == PromptStart::Began {
            return Ok(());
        }
        if turn.cancel.is_cancelled() {
            return Err(NotAccepted::Cancelled);
        }
        let joined = match &self.prompt {
            Some(prompt) => self.session.queue_accepted(prompt).map_err(|error| {
                NotAccepted::Unsaved(anyhow::anyhow!("could not save the message: {error}"))
            })?,
            None => false,
        };
        let accepted = self.start.send_if_modified(|told| {
            let accepts = *told == PromptStart::Pending && !self.stopping.is_cancelled();
            if accepts {
                *told = PromptStart::Began;
            }
            accepts
        });
        if accepted {
            return Ok(());
        }
        if joined {
            // Its request hears no, and its client sends it again.
            self.session.leave_queue(&self.turn);
        }
        Err(NotAccepted::Cancelled)
    }

    /// Takes the model turn's events until it drops its sender, opening
    /// and withdrawing input requests whose answers go to `control`. Holds
    /// `control` until then: a turn whose control channel closes fails, and
    /// requests nobody answered yet must stay open.
    pub(super) async fn show(
        &mut self,
        mut events: mpsc::UnboundedReceiver<SessionEvent>,
        control: mpsc::UnboundedSender<TurnControl>,
        mut cost: cost::TurnCost,
    ) {
        loop {
            // A streamed card held back for more arguments goes out when
            // the stream pauses instead.
            let event = if self.session.live().holds_previews() {
                match tokio::time::timeout(PREVIEW_PAUSE, events.recv()).await {
                    Ok(event) => event,
                    Err(_) => {
                        let held = self.session.live().held_previews();
                        self.session.feed.publish(held);
                        continue;
                    }
                }
            } else {
                events.recv().await
            };
            let event = match event {
                Some(SessionEvent::TitleRequested(title)) => {
                    self.name_session(*title);
                    continue;
                }
                Some(event) => event,
                None => break,
            };
            if let (SessionEvent::Run(RunEvent::StepStarted { .. }), Some(steps)) =
                (&event, &mut self.steps)
            {
                steps.advance(&self.session).await;
            }
            let wire = {
                let mut live = self.session.live();
                let mut wire = live.map(&event);
                if matches!(event, SessionEvent::Run(RunEvent::UsageUpdated { .. })) {
                    wire.extend(live.streamed_usage().map(FeedEvent::from));
                }
                wire
            };
            let mut wire = cost.priced(&event, wire, &self.session.id).await;
            let inserted = matches!(event, SessionEvent::MessageInserted(_));
            if inserted {
                self.inserted(wire.iter().map(|shown| &shown.event));
            }
            let shown = (self.session).name_queued(wire.iter_mut().map(|shown| &mut shown.event));
            if inserted
                || matches!(
                    event,
                    SessionEvent::Run(RunEvent::AssistantTextDelta { .. })
                )
            {
                self.session.feed.publish_conversation(wire);
            } else {
                self.session.feed.publish(wire);
            }
            self.session.queued_shown(&self.turn, shown);
            match event {
                SessionEvent::RunStarted { .. } => self.session.join_turn(),
                // Another run of the turn may follow, as once a plan is
                // approved.
                SessionEvent::RunFinished { .. } => {
                    self.session.turn_reads_no_more(ReadUpTo::ItsRun);
                }
                _ => {}
            }
            if let Some(keep) = &self.session.cache_warm {
                match &event {
                    SessionEvent::RunStarted { .. } => keep.run_started(),
                    SessionEvent::Run(RunEvent::ModelCallCompleted { metrics, .. }) => {
                        keep.model_call_completed(metrics, &cost.request_usage());
                    }
                    SessionEvent::Run(RunEvent::CompactionCompleted { .. }) => {
                        keep.prefix_rewritten();
                    }
                    _ => {}
                }
            }
            if inserted {
                self.began();
            }
            if let SessionEvent::Run(RunEvent::ProviderRetryScheduled { wait, .. }) = &event {
                self.session.retry_wait.began(*wait);
            }
            self.session.change_inputs(|inputs| {
                inputs.note(Asker::Turn, &control, &event, SystemTime::now())
            });
        }
    }
}

/// How long a model's stream may pause before the card of what it wrote
/// last is sent though its arguments grew little: long enough that a card
/// per pause stays at four a second for a stream that only trickles, short
/// enough to read as the stream itself.
const PREVIEW_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);

impl Drop for DaemonView {
    fn drop(&mut self) {
        if !self.ended {
            let (outcome, end) = failed(wire::TurnError {
                kind: wire::TurnErrorKind::Other,
                message: UNEXPECTED_STOP.to_owned(),
            });
            self.finish(Some(outcome), end);
        }
    }
}

impl TurnView for DaemonView {
    fn open_turn<'v>(
        &'v mut self,
        runtime: &SessionRuntime,
    ) -> (TurnIo, impl Future<Output = ()> + Send + use<'v>) {
        self.steps = Some(Steps::new(runtime.tools()));
        let (events, event_receiver) = mpsc::unbounded_channel();
        let (control_sender, control) = mpsc::unbounded_channel();
        (
            TurnIo { events, control },
            self.show(
                event_receiver,
                control_sender,
                cost::TurnCost::on(&runtime.current_model()),
            ),
        )
    }

    /// A plan the session kept its mode for reaches clients as a notice
    /// saying why. An approval that switched the permission mode changes
    /// the session's options, which clients see before the implementation
    /// turn.
    fn report_plan(
        &mut self,
        runtime: &SessionRuntime,
        _process_config: &Config,
        report: PlanReport,
    ) -> impl Future<Output = ()> + Send {
        let session = Arc::clone(&self.session);
        let notice = match report {
            PlanReport::Kept { notice } => Some(wire::SessionEvent::Notice { text: notice }),
            PlanReport::Switched => {
                // Before the implementation turn starts, so a change queued
                // during it still applies afterwards.
                // Both under the turn's lock, so a mode chosen after the
                // approval is not dropped with those before it.
                let mut turn = session.turn();
                turn.plan_switches += 1;
                session.queue.mode_overtaken();
                drop(turn);
                None
            }
        };
        async move {
            session.feed.publish(notice);
            session.refresh_options(runtime, &available_auths(runtime.credentials()).await);
        }
    }
}
