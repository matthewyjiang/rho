//! One prompt's turn, run in a task the daemon owns, so it goes on when the
//! client that sent the prompt disconnects.
//!
//! The turn reports to a [`DaemonView`], which sends its events to the
//! session's attached clients (#1657) and opens and withdraws the session's
//! input requests as the turn asks (#1660): its job is `waiting_for_input`
//! while an approval, plan approval, or question is open, `running`
//! otherwise. A request is never denied because no client is attached.

use std::{future::Future, sync::Arc};

use rho_protocol as wire;
use rho_sdk::CancellationToken;
use tokio::task::JoinHandle;

use super::{
    super::{jobs::TurnEnd, wire::state_event},
    bot::ChatInput,
    budget::{self, Lending},
    cancel::{end_waiting, runtime_unless_cancelled},
    cost,
    engine::Engine,
    handoff::Gate,
    held_context::UnsentContext,
    marks,
    opening::saved_replay,
    options::available_auths,
    pull_request_wake::AtTurnEnd,
    queue::Message,
    start::StartedTurn,
    suggestion::PersonTurn,
    LoadedSession,
};
use rho_bot::{Asker, BotSession};
use rho_sessions::{
    app::{
        prompt_content::{Prompt, PromptContext},
        session_commands::{self, CommandScope, PromptCommand},
        session_events::outcome,
        session_runtime::{
            failure_kind, model_scoped_config, turn_error, CancelCause, SessionRuntime, Turn,
            TurnOutcome, TurnStart, UnsavedCompaction, REASONING_DEADLINE_REACHED,
        },
    },
    config::Config,
    session::tree::MessageKey,
};
use wake::WakePrompt;

/// How a prompt's turn began, as the request that sent the prompt, and one
/// that sends it again with its key, learn it. A turn that completed
/// `Began`. A turn the daemon's stop interrupted before it began stays
/// `Pending`: the request answers `DaemonStopping` once the stop begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PromptStart {
    /// The turn has neither begun nor ended yet.
    Pending,
    /// The turn began: it saved its prompt, or, for `/compact`, its
    /// compaction started; or it must wait for capacity in the daemon-wide
    /// budget (see [`TurnTask::budget`]). It runs on.
    Began,
    /// The turn ended before it began, as this says: cancelled, timed out,
    /// or failed.
    Ended(wire::TurnOutcome),
}

/// How a prompt's turn ran, before the daemon records its end: a model
/// turn and a command that ran to its end both complete with an outcome.
pub(super) enum Ran {
    Completed(wire::TurnOutcome),
    Cancelled,
}

use rho_sdk::provider::PersistentReasoningTurn;

pub(super) enum TurnInput {
    Prompt {
        message: Arc<Message>,
        /// The message's content, read.
        input: Prompt,
        admitted: PersistentReasoningTurn,
        /// Who asked, for a session that answers in a channel.
        asker: Asker,
        /// The key the prompt's user message is saved under, if any (see
        /// [`StartedTurn::user_key`]).
        user_key: Option<MessageKey>,
    },
    /// A turn the daemon starts on its own.
    Daemon(DaemonTurn),
}

/// A turn the daemon starts on its own, with no client's prompt: what its
/// run starts from, and what clients are told as it begins. Its model input,
/// if any, is the daemon's, so clients are not shown it live as a user's
/// message: they see `notice` instead.
pub(super) struct DaemonTurn {
    pub(super) start: TurnStart,
    /// Told clients, as a notice, before the turn's run starts.
    pub(super) notice: Option<String>,
}

impl DaemonTurn {
    /// No prompt: the turn's first boundary delivers the background results
    /// that wait (see [`super::idle_wake`]), which clients see as cards. A
    /// session an agent of another runtime runs sends them as its run's
    /// prompt instead (see `acp_turns/daemon_turn.rs`).
    pub(super) fn delivery() -> Self {
        Self {
            start: TurnStart::Continue,
            notice: None,
        }
    }
}

/// One turn of a session whose job already recorded the turn's start.
pub(super) struct TurnTask {
    pub(super) session: Arc<LoadedSession>,
    /// The turn as it started: its id, its cancel, which a cancel sent for
    /// this turn trips even before the turn began its prompt, and its
    /// places in the queue on the session's runtime and, for a session
    /// another session started (#1714, see `budget`), in the daemon-wide
    /// budget's line.
    pub(super) turn: StartedTurn,
    /// Cancelled once the daemon stops: a turn cancelled then was
    /// interrupted, not cancelled by a client.
    pub(super) stopping: CancellationToken,
    /// The daemon's pull request service, through which the session's own
    /// branches are looked up after the turn (see [`marks::OwnBranches`]),
    /// whether or not its tools hold an inbox.
    pub(super) pull_requests: AtTurnEnd,
}

impl TurnTask {
    /// Runs the turn of `message`, whose content reads as `input` and which
    /// `asker` asked for, in a daemon task, which tells
    /// [`StartedTurn::start`] how the turn began.
    pub(super) fn spawn(
        self,
        input: Prompt,
        message: Arc<Message>,
        asker: Asker,
    ) -> JoinHandle<TurnEnd> {
        let user_key = self.turn.user_key.clone();
        tokio::spawn(self.run(TurnInput::Prompt {
            admitted: PersistentReasoningTurn::start(),
            message,
            input,
            asker,
            user_key,
        }))
    }

    /// Runs `turn`, which the daemon started on its own, in a daemon task.
    pub(super) fn spawn_daemon(self, turn: DaemonTurn) {
        tokio::spawn(self.run(TurnInput::Daemon(turn)));
    }

    /// Returns how it ended, once the job says so too.
    async fn run(self, input: TurnInput) -> TurnEnd {
        let Self {
            session,
            turn:
                StartedTurn {
                    id,
                    cancel,
                    runtime,
                    budget,
                    start,
                    message,
                    user_key: _,
                    limit,
                },
            stopping,
            pull_requests,
        } = self;
        let suggests = PersonTurn::started(&session, &id, &input);
        let mut runtime = match runtime_unless_cancelled(runtime, &cancel, &stopping).await {
            Ok(runtime) => runtime,
            Err(place) => {
                let view = DaemonView::new(session, id, start, message, stopping.clone());
                return end_waiting(place, view, input);
            }
        };
        // After the lock, so a panic too records the end before its release.
        let mut view = DaemonView::new(Arc::clone(&session), id, start, message, stopping.clone());
        if let TurnInput::Prompt { message, .. } = &input {
            view.runs(Arc::clone(message));
        }
        // With the limit when it cancelled the turn (see `within_limit`).
        let (ended, timed_out) = match &mut *runtime {
            // The daemon began stopping while the turn waited: it ends
            // interrupted without beginning its prompt, as the stop's do.
            Some(_) if stopping.is_cancelled() => (Ok(Ran::Cancelled), None),
            Some(Engine::Acp(turns)) => {
                let turn = async {
                    let slot = match budget::admit_agent(
                        &mut view,
                        budget,
                        turns.writer().cloned(),
                        &cancel,
                        &stopping,
                    )
                    .await
                    {
                        Ok(slot) => slot,
                        // Its prompt is saved, and starts no agent.
                        Err(NotAccepted::Cancelled)
                            if view.owes_prompt() && turns.writer().is_none() =>
                        {
                            budget::Slot::Unbudgeted
                        }
                        Err(NotAccepted::Cancelled) => return Ok(Ran::Cancelled),
                        Err(NotAccepted::Unsaved(error)) => {
                            return Err(wire::TurnError {
                                kind: wire::TurnErrorKind::Other,
                                message: format!("{error:#}"),
                            })
                        }
                    };
                    if matches!(slot, budget::Slot::Budgeted { .. }) {
                        let taken = session.take_agents_stricter_mode(turns).await;
                        taken.map_err(|error| wire::TurnError {
                            kind: wire::TurnErrorKind::Other,
                            message: format!("{error:#}"),
                        })?;
                    }
                    let environment = session.environment.current();
                    let run = async {
                        match input {
                            TurnInput::Prompt {
                                input,
                                message,
                                user_key,
                                ..
                            } if message.author == wire::PromptAuthor::Person => {
                                turns
                                    .run_turn(
                                        &mut view,
                                        input,
                                        user_key,
                                        message.written_by.as_ref(),
                                        environment,
                                        &cancel,
                                    )
                                    .await
                            }
                            TurnInput::Prompt { .. } => Err(wire::TurnError {
                                kind: wire::TurnErrorKind::Other,
                                message: client_rejected().0,
                            }),
                            // A wake's delivery, or the turn that continues
                            // one a restart interrupted, where the session's
                            // client takes the daemon's turns.
                            TurnInput::Daemon(turn) => {
                                turns
                                    .run_daemon_turn(&mut view, turn, environment, &cancel)
                                    .await
                            }
                        }
                    };
                    // Its agent makes its own model requests, so it lends
                    // its slot only while the agent waits on the served
                    // tools or a person alone.
                    let lending = Lending::WhileAgentBlocked;
                    let run = slot.run_budgeted(&session, lending, Box::pin(run));
                    tokio::pin!(run);
                    // No runtime of Rho's hears the daemon's stop
                    // (`handle.close()`), so the turn cancels its agent's
                    // run itself, and ends interrupted.
                    tokio::select! {
                        biased;
                        ended = &mut run => ended,
                        () = stopping.cancelled() => {
                            session.cancel_turn();
                            run.await
                        }
                    }
                };
                within_limit(&session, limit, &cancel, turn).await
            }
            Some(Engine::Rho(runtime)) => {
                let person = match &input {
                    TurnInput::Prompt {
                        input, user_key, ..
                    } => Some((input.person.clone(), user_key.clone())),
                    TurnInput::Daemon(_) => None,
                };
                let (fresh, wake_prompt) = match &input {
                    TurnInput::Prompt {
                        admitted, input, ..
                    } => {
                        let wake = wake::prompt_started(&session, &input.person).await;
                        let fresh = matches!(
                            wake,
                            WakePrompt::Prompt(super::t3_wake::PromptOrigin::Other)
                        )
                        .then(|| admitted.clone());
                        (fresh, Some(wake))
                    }
                    TurnInput::Daemon(_) => (None, None),
                };
                let reasoning = runtime.reasoning_turn(fresh);
                let blocked = reasoning.is_err();
                let (ended, timed_out) = {
                    let deadline = reasoning.as_ref().ok().cloned().flatten();
                    let turn = async {
                        let reasoning = reasoning?;
                        let admitted = budget::admit(&mut view, budget, &cancel, &stopping);
                        let slot = match admitted.await {
                            Ok(slot) => slot,
                            Err(NotAccepted::Cancelled) => {
                                if let (true, TurnInput::Prompt { input, .. }) =
                                    (view.owes_prompt(), input)
                                {
                                    // Back to the session, for its next prompt.
                                    drop(UnsentContext::take(&session, input.context));
                                }
                                return Ok(Ran::Cancelled);
                            }
                            Err(NotAccepted::Unsaved(error)) => return Err(error),
                        };
                        if matches!(slot, budget::Slot::Budgeted { .. }) {
                            session.take_stricter_mode(runtime).await?;
                        }
                        // Global settings that changed since the last turn,
                        // or while this one waited for its slot, reach the
                        // session now, before its prompt.
                        let global = tokio::select! {
                            biased;
                            global = session.settings.agent_config() => global.ok(),
                            // While a save of the file is waited for. The turn
                            // goes on to see the cancel or the stop, which
                            // keeps what its prompt carried.
                            () = cancel.cancelled() => None,
                            () = stopping.cancelled() => None,
                        };
                        let config = session.config_for_turn(runtime, global).await;
                        let turn = async {
                            match input {
                                TurnInput::Prompt {
                                    message,
                                    input,
                                    user_key,
                                    asker,
                                    ..
                                } => {
                                    let prompt = PromptTurn {
                                        wake_prompt: wake_prompt
                                            .expect("a client prompt classified before admission"),
                                        reasoning,
                                        input,
                                        author: message.author,
                                        prompted_by: message.prompted_by(),
                                        written_by: message.written_by.clone(),
                                        about: message.about.clone(),
                                        asker,
                                        user_key,
                                    };
                                    run_turn(
                                        runtime, &mut view, prompt, &config, &cancel, &stopping,
                                    )
                                    .await
                                }
                                TurnInput::Daemon(turn) => {
                                    run_daemon_turn(runtime, &mut view, turn, &config, &cancel)
                                        .await
                                }
                            }
                        };
                        slot.run_budgeted(&session, Lending::WhileWaiting, Box::pin(turn))
                            .await
                    };
                    let guarded = within_reasoning_deadline(&session, deadline.as_ref(), turn);
                    within_limit(&session, limit, &cancel, guarded).await
                };
                if blocked {
                    session.hold_wake();
                }
                if let Some((person, key)) = person.filter(|_| cancel.is_cancelled()) {
                    view.keep_owed(runtime, &person, key);
                }
                // Before the end is recorded, so the state event that
                // reports it follows the transcript's cut: a client reset
                // from then on gets the saved turn, then how it ended.
                save_transcript(&session, runtime);
                session.attach_reloaded_mcp(runtime).await;
                // The turn may have left new skills, prompts, or MCP prompts
                // behind; clients see them before they see the turn end.
                session.refresh_options(runtime, &available_auths(runtime.credentials()).await);
                if rejected_exchange(&ended) {
                    // Unlike a client closing the session, don't let idle
                    // unload stop work that hasn't finished yet.
                    session.turn().rejected = true;
                    session.background.set_held(true);
                    session.mark_wake_given_up();
                } else if !session.wake_held() {
                    wake::prompt_ended(&session, runtime, &stopping).await;
                }
                (
                    ended.map_err(|error| failure(&session, runtime, &error)),
                    timed_out,
                )
            }
            // Only the daemon's stop takes the runtime, after its last turn.
            None => (Ok(Ran::Cancelled), None),
        };
        let (outcome, end) = match (ended, timed_out) {
            (Ok(Ran::Completed(outcome)), _) => (Some(outcome), TurnEnd::Completed),
            // The daemon's stop already detached every client, so none
            // hears how the turn ended; the job records it interrupted.
            (Ok(Ran::Cancelled), _) if stopping.is_cancelled() => (None, TurnEnd::Interrupted),
            (Ok(Ran::Cancelled), Some(timeout_ms)) => (
                Some(wire::TurnOutcome::TimedOut { timeout_ms }),
                TurnEnd::TimedOut { timeout_ms },
            ),
            (Ok(Ran::Cancelled), None) if session.makes_way() => {
                (Some(wire::TurnOutcome::Cancelled), TurnEnd::Interrupted)
            }
            (Ok(Ran::Cancelled), None) => (Some(wire::TurnOutcome::Cancelled), TurnEnd::Cancelled),
            (Err(error), _) => {
                let (outcome, end) = failed(error);
                (Some(outcome), end)
            }
        };
        let left = runtime.as_ref().and_then(|engine| {
            let close = marks::TurnClose {
                end: &end,
                outcome: outcome.as_ref(),
                began: view.began_by(&end),
            };
            marks::turn_ended(&session, engine, &close)
        });
        let suggestion = suggests.and_then(|turn| turn.ended(outcome.as_ref(), runtime.as_ref()));
        view.end(outcome, end.clone());
        if let Some(suggestion) = suggestion {
            suggestion.begin(&session);
        }
        drop(runtime);
        if let Some(ended) = left {
            // In a task of its own: it asks until the forge answers, and
            // someone may wait for this turn.
            let branches = marks::OwnBranches::of(&session, pull_requests);
            tokio::spawn(branches.read(ended, stopping));
        }
        end
    }
}

/// A late result must not send a rejected exchange again. A malformed
/// response can end SDK retries too, but a later turn may still succeed.
fn rejected_exchange(ended: &anyhow::Result<Ran>) -> bool {
    use rho_sdk::ProviderErrorKind;

    match ended {
        Ok(Ran::Completed(wire::TurnOutcome::Answered { stop, .. })) => {
            *stop == wire::AnswerStop::Refusal
        }
        Ok(_) => false,
        Err(error) => {
            if failure_kind(error) == wire::TurnErrorKind::Authentication {
                return true;
            }
            let provider = error
                .chain()
                .find_map(|cause| cause.downcast_ref::<rho_sdk::ProviderError>());
            provider.is_some_and(|error| {
                error.is_content_filtered()
                    || matches!(
                        error.kind(),
                        ProviderErrorKind::ContextOverflow | ProviderErrorKind::Other
                    ) && !error.is_retryable()
            })
        }
    }
}

/// The error a turn that failed with `error` on `runtime` reports. Logged
/// whole, to the daemon's own log only: the error it reports hides an
/// authentication failure's text, which may echo credentials, from clients.
/// The provider's diagnostic goes to clients first if it may show; one an
/// authentication failure withholds is logged here instead, so it can be
/// read somewhere.
fn failure(
    session: &LoadedSession,
    runtime: &SessionRuntime,
    error: &anyhow::Error,
) -> wire::TurnError {
    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::turn", job = %session.job, error = format!("{error:#}"), "a turn failed");
    if let Some(diagnostic) = outcome::withheld_diagnostic(error) {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::turn",
            job = %session.job,
            diagnostic,
            "the provider's diagnostic for the failed authentication, withheld from clients"
        );
    }
    session
        .feed
        .publish(outcome::diagnostic_notice(error).map(|text| wire::SessionEvent::Notice { text }));
    client_error(session, runtime, error)
}

/// `error` on `session`'s `runtime` as clients are told it, hiding an
/// authentication failure's text, which may echo credentials.
pub(super) fn client_error(
    session: &LoadedSession,
    runtime: &SessionRuntime,
    error: &anyhow::Error,
) -> wire::TurnError {
    // The model the turn ran on, which a configure may have switched from
    // the config's.
    let model = model_scoped_config(&runtime.current_model(), &session.config());
    turn_error(error, &model)
}

/// Moves what the session saved since the last call, a turn's rows or
/// context added between turns, into its feed transcript, so a client that
/// attaches from now on replays it from the saved rows.
pub(super) fn save_transcript(session: &LoadedSession, runtime: &SessionRuntime) {
    // A turn that saved no rows stays in the buffer, as one whose rows could
    // not be read does, until a later turn saves.
    if let Some(saved) = saved_replay(&mut session.live(), runtime, &session.job) {
        session.feed.end_turn(saved);
    }
}

/// Replaces the feed's transcript with the rows the session's file replays
/// now that its conversation moved to another node of its tree, and
/// detaches the session's clients to replay it (see [`Feed::restart`]).
/// The new stream then says that the session rests with no turn to show,
/// since the job's last turn may not be part of the conversation any more
/// and its answer must not show over it, and how full the context is now.
/// The job rests idle without that turn's outcome for the same reason, so
/// a reopened session's feed neither replays the outcome nor attaches its
/// clients to the turn.
///
/// [`Feed::restart`]: super::feed::Feed::restart
pub(super) async fn restart_transcript(session: &LoadedSession, runtime: &SessionRuntime) {
    let (saved, usage) = {
        let mut live = session.live();
        live.forget_replayed();
        // The branch's own `ui` calls show its surfaces, as the replay
        // below reaches them.
        if let Some(surfaces) = runtime.tools().surfaces() {
            surfaces.reset();
        }
        let saved = saved_replay(&mut live, runtime, &session.job);
        if let Some(surfaces) = runtime.tools().surfaces() {
            surfaces.tell_waiting(rho_sessions::tools::ui::Found::Again);
        }
        (
            saved,
            live.context_usage(
                runtime.configured_context_window(),
                runtime.context_estimate(),
            ),
        )
    };
    // The conversation moved either way, so the old transcript cannot
    // stay. Rows that could not be read leave it empty, which must not
    // read as a conversation with nothing in it.
    let unread = saved.is_none()
        && runtime
            .saved_history()
            .is_some_and(|saved| saved.display_rows().is_err());
    let usage = cost::priced(vec![usage], &session.id).await;
    // A move waits for the turn under way, so the job is at rest. Rested
    // as the feed restarts, so a client that finds the job idle in the job
    // list attaches to the new stream, idle.
    // One that could not rest, as one whose next turn began meanwhile,
    // tells where it is instead.
    let mut turn = session.turn();
    if let Some(guest) = turn.guest.take() {
        guest.cancel();
    }
    session.feed.restart(saved, || {
        let moved = session
            .jobs
            .conversation_moved(&session.job)
            .inspect_err(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::turn", job = %session.job, %error, "could not rest the job after its conversation moved");
            })
            .ok()
            .or_else(|| session.jobs.get(&session.job).map(|record| record.moved()));
        moved.map(|moved| state_event(&moved))
    });
    drop(turn);
    session.jobs.wait_saved(&session.job);
    session.cache_warm_conversation_moved();
    let unread = unread.then(|| wire::SessionEvent::Notice {
        text: "could not read the conversation's saved rows; the next turn still continues from it"
            .into(),
    });
    session.feed.publish(usage.into_iter().chain(unread));
}

/// Wake an out-of-provider wait too, draining the run through the normal
/// cancellation path so paired tool results and the cutoff are saved.
async fn within_reasoning_deadline(
    session: &LoadedSession,
    deadline: Option<&PersistentReasoningTurn>,
    turn: impl Future<Output = anyhow::Result<Ran>>,
) -> anyhow::Result<Ran> {
    let Some(deadline) = deadline else {
        return turn.await;
    };
    tokio::pin!(turn);
    if deadline.deadline().remaining().is_zero() {
        session.hold_wake();
        anyhow::bail!(REASONING_DEADLINE_REACHED);
    }
    let ended = tokio::select! {
        biased;
        () = deadline.expired() => {
            session.cancel_turn_for(&session.turn(), CancelCause::ReasoningDeadline);
            turn.await
        }
        ended = &mut turn => ended,
    };
    if deadline.deadline().remaining().is_zero() {
        session.hold_wake();
        anyhow::bail!(REASONING_DEADLINE_REACHED);
    }
    ended
}

/// A client's prompt, as its turn runs it.
struct PromptTurn {
    wake_prompt: WakePrompt,
    reasoning: Option<PersistentReasoningTurn>,
    input: Prompt,
    author: wire::PromptAuthor,
    prompted_by: wire::PromptedBy,
    /// Who wrote it, when the person did not.
    written_by: Option<wire::MessageOrigin>,
    about: Option<Box<wire::PromptAbout>>,
    /// Who asked, for a session that answers in a channel.
    asker: Asker,
    /// The key its user message is saved under, if any.
    user_key: Option<MessageKey>,
}

/// Begins a prompt on `runtime` and runs it: the T3 wake watcher's wait
/// when it is one, its slash command when the person's message starts with
/// one the daemon runs, else a model turn on it. The prompt's context goes
/// to the model of a model turn or an agent's, never into the shown
/// message; a prompt that runs neither holds it for the next one. A
/// command the daemon cannot run fails the turn as a configuration error
/// before the prompt is saved, as does a prompt from the client, `author`,
/// that does not start a workflow. A turn that has yet to begin its prompt as
/// the daemon begins `stopping` ends without saving it: the prompt was
/// refused, or, once accepted, waits in the queue ([`DaemonView::accept`]).
async fn run_turn(
    runtime: &mut SessionRuntime,
    view: &mut DaemonView,
    PromptTurn {
        wake_prompt,
        reasoning,
        input: prompt,
        author,
        prompted_by,
        written_by,
        about,
        asker,
        user_key,
    }: PromptTurn,
    config: &Config,
    cancel: &CancellationToken,
    stopping: &CancellationToken,
) -> anyhow::Result<Ran> {
    let Prompt {
        person: input,
        context,
    } = prompt;
    // Back to the session, for its next prompt, unless a model turn sends it.
    let context = UnsentContext::take(&view.session, context);
    let person = author == wire::PromptAuthor::Person && written_by.is_none();
    let owner = matches!(asker, Asker::Owner) && person;
    let chat_input = if person && prompted_by == wire::PromptedBy::Person {
        ChatInput::OwnerPrompt(about.as_deref())
    } else {
        ChatInput::Other
    };
    view.session.bot_turn_began(runtime, asker, chat_input)?;
    let mut scope = match runtime.begin_prompt(config).await {
        Ok(scope) => scope,
        // A daemon session loads again only once the daemon unloads it.
        Err(error) if error.is::<UnsavedCompaction>() => anyhow::bail!(UNSAVED_COMPACTION),
        Err(error) => return Err(error),
    };
    if scope.attached_tool_sources() {
        view.session.tool_sources_attached(runtime).await;
    }
    scope.set_reasoning_turn(reasoning);
    if let Some(key) = user_key {
        scope.key_user_message(key);
    }
    // A cancel sent before the prompt began only tripped `cancel`, and the
    // daemon's stop `stopping`: the turn ends here, before it saves the
    // prompt or calls the model, and dropping `scope` ends the prompt. From
    // here on a cancel reaches the prompt through the session's handle, as
    // the stop does once it closes that.
    let is_over = || cancel.is_cancelled() || stopping.is_cancelled();
    if is_over() {
        return Ok(Ran::Cancelled);
    }
    let origin = match wake_prompt {
        WakePrompt::Prompt(origin) => origin,
        // The wait shows its prompt as the person's message.
        WakePrompt::Watch(_) if author != wire::PromptAuthor::Person => {
            anyhow::bail!(client_rejected())
        }
        WakePrompt::Watch(signal) => return wake::watch(view, &scope, &input, signal?).await,
    };
    let home = rho_other_agents::paths::home_dir();
    let command = if let Some(about) = about.as_deref() {
        let model = PromptContext::about(about, &input).map_err(anyhow::Error::msg)?;
        Ok(PromptCommand::Turn {
            input: model,
            calls: Vec::new(),
        })
    } else if let Some(wire::MessageOrigin::Discord { .. }) = &written_by {
        // What people write there is no command.
        Ok(PromptCommand::Turn {
            input: input.clone(),
            calls: Vec::new(),
        })
    } else {
        let commands = CommandScope::of(runtime, home.as_deref(), config);
        // Expansion can wait on an MCP server, so a cancel drops it.
        tokio::select! {
            biased;
            () = scope.cancellation().cancelled() => return Ok(Ran::Cancelled),
            command = session_commands::resolve(input.clone(), &commands, view.session.commands()) => command,
        }
    };
    let command = command?;
    if author != wire::PromptAuthor::Person && !matches!(command, PromptCommand::StartWorkflow(_)) {
        anyhow::bail!(client_rejected());
    }
    let private = owner
        && matches!(origin, super::t3_wake::PromptOrigin::Other)
        && matches!(command, PromptCommand::Turn { .. });
    let turn = match command {
        PromptCommand::Turn {
            input: model,
            calls,
        } => Turn {
            display: input,
            model: wake::model_input(&origin, model),
            calls,
            origin: written_by,
            about,
        },
        PromptCommand::RunAsAgent(task) => {
            runtime.rebind_agent(&scope, &task, config).await?;
            // Events map with the agent's tools from now on, and clients
            // see the agent's options, its model among them, before its
            // turn's output.
            view.session
                .live()
                .rebind_tools(runtime.tools(), runtime.configured_context_window());
            view.session
                .refresh_options(runtime, &available_auths(runtime.credentials()).await);
            Turn {
                display: input,
                model: task.input,
                calls: Vec::new(),
                origin: written_by,
                about,
            }
        }
        PromptCommand::Compact { instructions } => {
            return compact(runtime, view, &scope, &input, instructions).await;
        }
        PromptCommand::Handoff { instructions } => {
            return super::handoff::command(runtime, view, &scope, &input, instructions, config)
                .await;
        }
        PromptCommand::StartWorkflow(start) => {
            return start_workflow(runtime, view, &scope, input, author, start, config).await;
        }
    };
    // A rebind hears no cancel, and nothing since the last look hears the stop
    // before it closes the handle.
    if is_over() {
        return Ok(Ran::Cancelled);
    }
    // After an agent's rebind, which may change the model; before the
    // context is sent, which a turn that does not start leaves held.
    if let Gate::Cancelled = super::handoff::before_turn(view, runtime, &scope, config).await? {
        return Ok(Ran::Cancelled);
    }
    if !view.may_save_prompt() {
        return Ok(Ran::Cancelled);
    }
    runtime.begin_reasoning_turn(&scope)?;
    let mut turn = Turn {
        model: context.send().before(turn.model),
        ..turn
    };
    if let (Some(BotSession::Chat(chat)), true) = (&view.session.bot, private) {
        let blocks = chat.news().into_iter().map(PromptContext::of);
        let news = blocks
            .reduce(|all, next| next.after(all))
            .unwrap_or_default();
        turn.model = news.before(turn.model);
    }
    // The command stays the shown message; the model gets its expansion.
    view.session
        .live()
        .prompt(&turn.display, turn.origin.clone(), turn.about.clone());
    // A turn builds a large future; keep it on the heap.
    let ended = Box::pin(runtime.run_prompt_turn(view, &scope, turn, config)).await?;
    Ok(match ended {
        TurnOutcome::Completed(run) => {
            view.session.channel_turn_stopped(run.stop_reason());
            Ran::Completed(outcome::finished(&run))
        }
        TurnOutcome::Cancelled => Ran::Cancelled,
    })
}

/// Runs `turn`, a model turn the daemon starts on its own, with normal
/// persistence, child boundary delivery, cancellation, and plan handoff.
async fn run_daemon_turn(
    runtime: &mut SessionRuntime,
    view: &mut DaemonView,
    DaemonTurn { start, notice }: DaemonTurn,
    config: &Config,
    cancel: &CancellationToken,
) -> anyhow::Result<Ran> {
    // A trigger can disappear while the turn waits for a slot or during
    // handoff. Skip only deliveries with no other results left to take.
    let empty_delivery = |session: &LoadedSession| {
        matches!(start, TurnStart::Continue)
            && !session
                .background
                .awaited()
                .is_some_and(|work| work.has_result())
    };
    let delivered_nothing = Ran::Completed(wire::TurnOutcome::Answered {
        text: String::new(),
        stop: wire::AnswerStop::Command,
    });
    if empty_delivery(&view.session) && !cancel.is_cancelled() {
        return Ok(delivered_nothing);
    }
    view.session
        .bot_turn_began(runtime, Asker::Other, ChatInput::Other)?;
    let mut scope = runtime.begin_prompt(config).await?;
    runtime.resume_reasoning_turn(&mut scope)?;
    if scope.attached_tool_sources() {
        view.session.tool_sources_attached(runtime).await;
    }
    if cancel.is_cancelled() {
        return Ok(Ran::Cancelled);
    }
    if let Gate::Cancelled = super::handoff::before_turn(view, runtime, &scope, config).await? {
        return Ok(Ran::Cancelled);
    }
    if empty_delivery(&view.session) {
        return Ok(delivered_nothing);
    }
    // Clients see the notice live, and the saved prompt on replay.
    view.session
        .feed
        .publish(notice.map(|text| wire::SessionEvent::Notice { text }));
    if matches!(start, TurnStart::Continue) {
        runtime.begin_delivery();
    }
    // A daemon killed from here on has its successor tell of the cut turn.
    view.session.jobs.wait_saved(&view.session.job);
    let ended = Box::pin(runtime.run_prompt_turn(view, &scope, start, config)).await?;
    Ok(match ended {
        TurnOutcome::Completed(run) => Ran::Completed(outcome::finished(&run)),
        TurnOutcome::Cancelled => Ran::Cancelled,
    })
}

/// The outcome of a turn that failed with `error`, and the end its job
/// records: failed, with the error's message.
fn failed(error: wire::TurnError) -> (wire::TurnOutcome, TurnEnd) {
    let end = TurnEnd::Failed(error.message.clone());
    (wire::TurnOutcome::Failed { error }, end)
}

/// The message a turn records, and a prompt still waiting for it gets,
/// when its task stops without ending it.
const UNEXPECTED_STOP: &str = "the turn stopped unexpectedly; see the daemon log";

/// Why a session whose compacted context could not be saved refuses every
/// prompt, and what reloads it from its file.
pub(super) const UNSAVED_COMPACTION: &str =
    "could not continue session: its compacted context was not saved; \
detach every client and wait for the daemon to unload the idle session, so the next prompt or \
attach reopens it from its file";

#[path = "turn_commands.rs"]
mod commands;
use commands::{client_rejected, compact, start_workflow};

#[path = "turn_limit.rs"]
mod limit;
use limit::within_limit;
pub(super) use limit::TurnLimit;

#[path = "turn_view.rs"]
mod view;
pub(super) use view::{DaemonView, NotAccepted};

#[path = "turn_wake.rs"]
mod wake;

#[cfg(test)]
#[path = "turn_accepted_tests.rs"]
mod accepted_tests;

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
