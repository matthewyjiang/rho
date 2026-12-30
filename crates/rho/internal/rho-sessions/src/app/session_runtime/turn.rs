//! One model turn: the prompt's run, saved as it goes, with what it reports
//! sent to the host as [`SessionEvent`]s.
//!
//! The turn owns everything that does not depend on the host: the step
//! checkpoints and the settled save, the session hooks, and the background
//! work (subagents, processes, workflows) that outlives prompts. The host
//! shows the events and answers the requests among them; see
//! [`super::events`].

use rho_protocol::MessageOrigin;
use rho_sdk::{
    model::{MessageTime, ToolCall},
    RunOutcome, UserInput,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::{
    delegation::{Delegation, OfferedDisplays},
    events::{SessionEvent, TurnControl},
    instructions::{InstructionSwitch, NextInstructions, Running},
    origin_stamp::stamp_origin,
    persist::TurnCheckpoint,
    prompt_gate::ActiveWork,
    pump::{pump, ApprovalSource, EventSource, PumpSources, TurnRecorder},
    shown_outputs::CallWatcher,
    PromptScope, SessionRuntime,
};
use crate::app::background_delivery::BackgroundSources;
use crate::config::Config;
use crate::session::{settled_turn::TurnEnd, workspace_checkpoint::CheckpointOutcome};
use crate::tools::request_secret::SessionSecretAsks;

/// A model turn: `model` is what the run sends, `display` the prompt as the
/// user sent it, which the turn saves for display. `calls` run as one host
/// batch before the first model request.
pub struct Turn {
    pub display: UserInput,
    pub model: UserInput,
    pub calls: Vec<ToolCall>,
    /// Who wrote the prompt, when the person did not: saved with it, and
    /// named to the model when another session sent it.
    pub origin: Option<MessageOrigin>,
    pub about: Option<Box<rho_protocol::PromptAbout>>,
}

/// What a turn starts its run from: a prompt, or the history the session
/// was reopened with, as a workflow node continues its saved session after
/// an unclean exit.
pub enum TurnStart {
    Prompt(Turn),
    /// Continue the history the session was opened with; see
    /// [`rho_sdk::Session::continue_history`]. The turn inserts no user
    /// message and asks for no title.
    Continue,
}

impl From<Turn> for TurnStart {
    fn from(turn: Turn) -> Self {
        Self::Prompt(turn)
    }
}

/// What the run is started with, once the turn saved its prompt.
enum RunInput {
    Prompt {
        model: UserInput,
        calls: Vec<ToolCall>,
    },
    Continue,
}

/// How a turn talks to its host. Keep the control sender until the turn
/// returns: a turn whose control channel closes fails, since nothing can
/// answer its requests any more.
pub struct TurnIo {
    /// Where the turn reports what happens. Unbounded on purpose: the run
    /// never waits for a slow host to take an event, as the pump that
    /// forwarded events itself once did. A host that buffers per subscriber,
    /// such as the daemon's ring buffer, bounds its own backlog.
    pub events: UnboundedSender<SessionEvent>,
    pub control: UnboundedReceiver<TurnControl>,
}

impl TurnIo {
    /// Reports `event`. A host that stopped listening has failed the turn
    /// through [`TurnControl::HostFailed`] or is going away, so a closed
    /// channel is not an error here.
    pub(super) fn emit(&self, event: SessionEvent) {
        let _ = self.events.send(event);
    }
}

/// How a turn ended, when it did not fail.
#[derive(Debug)]
pub enum TurnOutcome {
    /// The run finished and the turn was saved; the outcome carries its
    /// stop reason and reply.
    Completed(RunOutcome),
    /// The run was cancelled; what it did so far was saved.
    Cancelled,
}

impl TurnOutcome {
    /// Whether the turn reached the model's final answer, including one the
    /// provider truncated or refused. Cancelled and step-limited turns did
    /// not.
    pub(super) fn answered(&self) -> bool {
        match self {
            Self::Completed(outcome) => match outcome.stop_reason() {
                rho_sdk::StopReason::EndTurn
                | rho_sdk::StopReason::MaxTokens
                | rho_sdk::StopReason::Refusal => true,
                rho_sdk::StopReason::MaxSteps => false,
                // `StopReason` is non-exhaustive; hosts report a reason a
                // newer SDK adds as an ended turn.
                _ => true,
            },
            Self::Cancelled => false,
        }
    }
}

impl SessionRuntime {
    /// Runs `turn` to its end within `prompt`, reporting through `io`, then
    /// takes the secrets given during it out of the session's processes.
    /// Failures are saved with what the turn showed and reported to the
    /// session's hooks before they return; one on the provider's
    /// credentials has the next prompt renew them.
    /// The first prompt this runtime saves asks the host, through `io`, to
    /// name the session with the title agent `process_config` configures
    /// (see `title.rs`). Hosts run turns through
    /// [`Self::run_prompt_turn`], so none skips the plan handoff.
    pub(super) async fn run_turn(
        &mut self,
        prompt: &PromptScope,
        start: impl Into<TurnStart>,
        io: TurnIo,
        process_config: &Config,
    ) -> anyhow::Result<TurnOutcome> {
        // Secrets a person gave during the turn reach its commands only
        // (`request_secret`), however it ends. A session whose host asks for
        // none, such as a delegated agent sharing its parent's environment,
        // leaves them to the turn that asked.
        let _secrets = match self.build.host.session_secret_asks {
            SessionSecretAsks::Available => {
                Some(self.build.host.environment.secrets_end_with_turn())
            }
            SessionSecretAsks::Unavailable => None,
        };
        let _active = self.activate_reasoning(prompt)?;
        let result = self
            .run_delegated(prompt, start.into(), io, process_config)
            .await;
        self.note_credential_failure(&result);
        if result.is_err() {
            self.ask_for_title_again();
        }
        result
    }

    /// Runs `turn` beside the session's background work.
    async fn run_delegated(
        &mut self,
        prompt: &PromptScope,
        start: TurnStart,
        mut io: TurnIo,
        process_config: &Config,
    ) -> anyhow::Result<TurnOutcome> {
        let stored = self.stored()?.cloned();
        let mut delegation = Delegation::attach(
            &self.built.session,
            BackgroundSources {
                peer_sessions: self.build.host.peer_sessions.as_ref(),
                lost_work: self.build.host.lost_work.as_ref(),
                answers: self
                    .build
                    .host
                    .starter_report
                    .as_ref()
                    .map(|report| report.questions().answers()),
                ..BackgroundSources::of(&self.built.tools)
            },
            self.background_wait(),
            stored.as_ref(),
            self.storage.persistence(),
            &mut self.held_notices,
        )?
        .ends_on(self.build.host.starter_report.clone())
        .answering(self.build.host.bot.clone());
        let displays = delegation.offered_displays();
        // Children outlive a cancelled, failed, or step-limited prompt, as they
        // do across TUI turns: T3 Code cancels the open prompt to send each
        // mid-turn message. The next prompt waits for and delivers them and
        // their undelivered notices; only tearing the session down stops
        // them.
        let result = Delegation::drive(
            &mut delegation,
            self.drive_prompt(prompt, start, displays, &mut io, process_config),
        )
        .await;
        self.held_notices = delegation.hold_notices();
        result
    }

    async fn drive_prompt(
        &mut self,
        prompt: &PromptScope,
        start: TurnStart,
        displays: OfferedDisplays,
        io: &mut TurnIo,
        process_config: &Config,
    ) -> anyhow::Result<TurnOutcome> {
        let (checkpoint, input, prompted) = match start {
            TurnStart::Prompt(Turn {
                display,
                model,
                calls,
                origin,
                about,
            }) => {
                // Stamp before the checkpoint copies it, so the saved turn
                // finds the exact message the run appends.
                let model = stamp_origin(model, origin.as_ref()).stamped(MessageTime::now());
                (
                    self.install_turn_checkpoint(&display, &model, origin, about),
                    RunInput::Prompt { model, calls },
                    Some(display),
                )
            }
            TurnStart::Continue => (
                self.install_continuation_checkpoint(),
                RunInput::Continue,
                None,
            ),
        };
        let checkpoint = checkpoint?;
        let result = async {
            // The workspace checkpoint opens first, while the conversation's
            // leaf is still the one a rewind of this turn returns to.
            let paused = self.begin_workspace_checkpoint()?;
            // The prompt is durable before anything runs, so a host that
            // dies mid-turn still replays it.
            let inserted = self.insert_user_message(&checkpoint, prompt)?;
            io.emit(SessionEvent::MessageInserted(inserted));
            // Named from the prompt as the user sent it, beside the run, so
            // a long first turn does not hold the title up.
            if let Some(job) = prompted
                // A session of the bot has its place's name.
                .filter(|_| self.build.host.bot.is_none())
                .and_then(|prompt| self.request_title(process_config, &prompt))
            {
                io.emit(SessionEvent::TitleRequested(Box::new(job)));
            }
            for text in self.opening_notices.drain(..).chain(paused) {
                io.emit(SessionEvent::Notice { text });
            }
            if let Some(card) = self.opening_card.take() {
                io.emit(SessionEvent::Card(card));
            }
            self.drive_run(prompt, &checkpoint, input, displays, io, process_config)
                .await
        }
        .await;
        let ended = match &result {
            Ok(TurnOutcome::Completed(_)) => CheckpointOutcome::Completed,
            Ok(TurnOutcome::Cancelled) => CheckpointOutcome::Cancelled,
            Err(_) => CheckpointOutcome::Failed,
        };
        for text in self.finalize_workspace_checkpoint(ended) {
            io.emit(SessionEvent::Notice { text });
        }
        // The run is over, so the session is idle again.
        if let Err(error) = self.built.session.set_checkpoint_store(None) {
            tracing::warn!(target: "rho_coding_agent::app::session_runtime::turn", %error, "could not remove turn checkpoint store");
        }
        result
    }

    async fn drive_run(
        &mut self,
        prompt: &PromptScope,
        checkpoint: &TurnCheckpoint,
        input: RunInput,
        displays: OfferedDisplays,
        io: &mut TurnIo,
        process_config: &Config,
    ) -> anyhow::Result<TurnOutcome> {
        let mut next_instructions = self.prepare_instructions().await;
        let started = match input {
            RunInput::Prompt { model, calls } if calls.is_empty() => {
                self.built.session.start(model).await
            }
            RunInput::Prompt { model, calls } => {
                self.built.session.start_with_tool_calls(model, calls).await
            }
            RunInput::Continue => self.built.session.continue_history().await,
        };
        let mut run = match started {
            Ok(run) => run,
            Err(error) => {
                let error = anyhow::Error::from(error);
                self.persist_failed_turn(prompt, checkpoint, &error, process_config);
                self.dispatch_failed(&error.to_string());
                return Err(error);
            }
        };
        prompt.activate(ActiveWork::model_run(&run, checkpoint.clone()));
        io.emit(SessionEvent::RunStarted {
            keys: checkpoint.keys(),
        });
        let cancel = run.cancellation_handle();
        let mut approval_receiver = self.built.approval_receiver.take();
        // Plan approvals belong to the tool set, which outlives this prompt
        // and is swapped by an agent rebind, so they are handed back after.
        let mut plan_approvals = self.built.tools.take_plan_permission_requests();
        let mut secret_asks = self.built.tools.take_secret_requests();
        let pumped = pump(
            PumpSources {
                cancel,
                // A host that cannot ask a person gets no questions; the
                // turn declines them.
                questions: self.build.host.questions,
                events: EventSource::Run(&mut run),
                approvals: ApprovalSource::Receiver(approval_receiver.as_mut()),
                plan_approvals: plan_approvals.as_mut(),
                secret_asks: secret_asks.as_mut(),
                recorder: Some(TurnRecorder {
                    offered: displays,
                    watcher: CallWatcher::default(),
                    checkpoint,
                }),
                instructions: Some(InstructionSwitch {
                    next: &mut next_instructions,
                    running: Running {
                        agent: &mut self.agent,
                        template: &mut self.built.prompt_template,
                        prompt: &mut self.built.prompt,
                        diagnostics: &self.built.diagnostics,
                        advisor: self.built.tools.advisor(),
                    },
                }),
                hooks: self.built.runtime.hooks(),
                session: self.built.session.id(),
                diagnostics: &self.built.diagnostics,
            },
            io,
        )
        .await;
        self.built
            .tools
            .restore_plan_permission_requests(plan_approvals);
        self.built.tools.restore_secret_requests(secret_asks);
        self.built.approval_receiver = approval_receiver;
        if let Err(error) = pumped {
            run.cancel();
            let _ = run.outcome().await;
            // It may have compacted without the pump there to hear of it.
            if let NextInstructions::Move(_) = &next_instructions {
                self.adopt_instructions(&mut next_instructions);
            }
            io.emit(SessionEvent::RunClosed);
            self.persist_failed_turn(prompt, checkpoint, &error, process_config);
            self.dispatch_failed(&error.to_string());
            return Err(error);
        }
        let outcome = run.outcome().await;
        self.settle_reasoning_turn()?;
        // The committed turn is the settled context; in-run updates were estimates.
        let context = self.built.session.context_estimate();
        // A run whose last request followed a compaction starts no step that
        // would report its size.
        self.built
            .diagnostics
            .observe_prompt_tokens(context.provider_reported_tokens());
        io.emit(SessionEvent::RunFinished { context });
        match outcome {
            Ok(outcome) => {
                if let Err(error) = self.settle_turn(prompt, checkpoint, &outcome) {
                    self.dispatch_failed(&error.to_string());
                    return Err(error);
                }
                self.completed_runs = self.completed_runs.saturating_add(1);
                self.built
                    .runtime
                    .hooks()
                    .session_completed(self.built.session.id(), self.completed_runs);
                Ok(TurnOutcome::Completed(outcome))
            }
            Err(rho_sdk::Error::Cancelled) => {
                let settled = prompt.settle(TurnEnd::Cancelled);
                if let Err(error) =
                    self.persist_turn(checkpoint, settled, /*assistant_text*/ None)
                {
                    self.dispatch_failed(&error.to_string());
                    return Err(error);
                }
                Ok(TurnOutcome::Cancelled)
            }
            Err(error) => {
                let error = anyhow::Error::from(error);
                self.persist_failed_turn(prompt, checkpoint, &error, process_config);
                self.dispatch_failed(&error.to_string());
                Err(error)
            }
        }
    }
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
