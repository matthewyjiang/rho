//! Steering a session's running turn: staging input for its next model
//! request, and withdrawing a steer before it applies.
//!
//! A steer answers with the id the run accepted it under, and the session's
//! live mapper keeps its content until the run applies it, which shows as a
//! user message carrying that id (see
//! [`rho_sessions::app::session_events::LiveEvents::steered`]). A session an agent
//! of another runtime runs takes the steer into its turn's run instead, which
//! journals it as [`rho_other_agents::run_artifacts::AttachmentEvent::Steered`] once the
//! agent took it ([`super::acp_steer`]). Neither request loads a session:
//! one that is not loaded has no turn to steer. A steer sent again with the
//! idempotency key of one the session took stages nothing and answers as
//! that one did ([`super::steer_keys`]).
//!
//! A steer another session sends is a message to the turn as a prompt is to
//! the turn it starts: it counts toward the two sessions' conversation
//! budget ([`super::peer_hops`]), and one that names a key the sender
//! registered, as the `sessions` tool's `prompt` does when it joins a turn,
//! has the turn owe the sender the notice of its end ([`super::peer_wake`]).
//! One from a linked machine's session names none and is owed no such notice,
//! but asks more of a session that reports to it.
//! Either is held to the mode its sender's grant allows ([`super::mode_cap`]).

use std::sync::Arc;

use rho_protocol::{
    ContentBlock, ErrorCode, IdempotencyKey, MessageOrigin, PromptedBy, RpcError,
    SessionCapability, SessionSteerQuery, SessionSteerResponse, SessionUnsteerParams,
    SessionUnsteerResponse, SteerId, TurnId, UnsteerOutcome,
};
use rho_sdk::{SteeringId, SteeringRetraction, UserInput};

use super::{
    super::{
        jobs::{PersonWaits, SentSteer, SessionJob},
        wire::session_to_wire,
    },
    acp_steer::{AcpSteerError, Undelivered, STEER_SLOTS},
    marks::Sender,
    mode_cap,
    prompt_keys::row_key,
    queue::Message,
    reopen::parse_session,
    sent_by::speaker,
    steer_keys, KeyDigest, LoadedSession, SessionLimit, Sessions,
};
use rho_other_agents::grant_limits::ModeCap;
use rho_other_agents::{agent_runtime::AgentRuntime, cli_runtime::CliPrompt};
use rho_sessions::app::{
    peer_sessions::Receipt,
    prompt_content::{steer_input, Prompt, PromptContext},
    session_address::Addressed,
    session_events::{steer_to_wire, user_message_id},
    session_runtime::{stamp_origin, SteerError, SteerSave},
};

impl Sessions {
    /// Stages the steer's text and attachments for the running turn's next
    /// model request, and answers with the id it applies under as soon as
    /// the run staged it, which it does whatever it is waiting on: a tool
    /// call, a compaction, or the end of background work it holds its
    /// completion for. Attachments are checked as a prompt's blocks are, and
    /// an image needs the session to take attachments, as a prompt's does.
    /// A session an agent of another runtime runs takes it into its turn's
    /// run instead ([`super::acp_steer`]).
    pub(in crate::app::daemon_host) async fn steer(
        &self,
        query: SessionSteerQuery,
    ) -> Result<SessionSteerResponse, RpcError> {
        self.steer_within(query, /*limit*/ None).await
    }

    /// [`Self::steer`], refused when its session is beyond `limit`, a
    /// linked machine's. A steer naming the idempotency key of one the
    /// session took answers with that one's id and stages nothing.
    pub(in crate::app::daemon_host) async fn steer_within(
        &self,
        query: SessionSteerQuery,
        limit: Option<&SessionLimit>,
    ) -> Result<SessionSteerResponse, RpcError> {
        let by_person = query.from_person();
        let attaches = query
            .attachments
            .iter()
            .any(|block| matches!(block, ContentBlock::Image { .. }));
        let sender = match by_person {
            true => PromptedBy::Person,
            false => PromptedBy::Agent,
        };
        self.check_channel_sender(&query.params.session, sender)?;
        let input = steer_input(query.params.text, &query.attachments).map_err(|error| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("could not read the steer's attachments: {error}"),
            )
        })?;
        let digest = query
            .idempotency_key
            .as_ref()
            .map(|key| key_digest(&query.params.session, key))
            .transpose()?;
        let Some(session) = self.loaded_session(&query.params.session).await? else {
            return match digest {
                Some(digest) => {
                    self.steered_unloaded(&query.params.session, &digest, limit)
                        .await
                }
                None => Err(not_steerable()),
            };
        };
        if let Some(limit) = limit {
            limit.admits(&session)?;
        }
        // A steer sent again answers as the first did, though what the
        // session takes changed since. The keys stay held while the steer
        // stages, so one sent again meanwhile waits for it and finds its key.
        let keyed = match digest {
            Some(digest) => {
                let keys = session.steer_keys.lock().await;
                if let Some(id) = keys.get(&digest) {
                    return Ok(SessionSteerResponse { id: id.clone() });
                }
                Some((keys, digest))
            }
            None => None,
        };
        session.require(SessionCapability::Steer)?;
        if attaches {
            session.require(SessionCapability::Attachments)?;
        }
        let prompter = self.prompter(limit, query.from);
        let agent = prompter.as_ref().and_then(Addressed::local);
        let agent = agent.cloned().map(session_to_wire);
        let speaker = speaker(agent.as_ref(), by_person);
        // As a prompt of a linked machine's that names no session.
        let by_owner = by_person || (limit.is_some() && prompter.is_none());
        let sender = match by_person {
            true => Sender::Person,
            false => Sender::SessionControl,
        };
        let tally = {
            let _turn = session.turn();
            self.tally(sender, prompter.as_ref(), &session)?
        };
        let written_by = prompter
            .as_ref()
            .and_then(|prompter| self.written_by(prompter, limit));
        let staging = Staging {
            expected: query.expected_turn.as_ref(),
            cap: query.max_permission_mode.map(ModeCap::from_wire),
            by_person,
        };
        // A direct steer must not overtake an earlier saved steer.
        session.join_one_by_one().await;
        let Staged {
            steer: response,
            turn,
        } = stage(&session, input, written_by, staging).await?;
        tally.count(&self.jobs, &session);
        if let (Some(prompter), Some(turn)) = (&prompter, turn) {
            // A turn that ended since, as one cancelled, owes nothing.
            let slot = session.turn();
            if slot.active.as_ref() == Some(&turn) {
                session.peer_wake.links.heard_message_from(prompter.clone());
                match (prompter, &query.idempotency_key) {
                    // Only a session here registers a key to hear by.
                    (Addressed::There(_), _) => self.asked_more(&session, prompter),
                    (Addressed::Here(_), Some(key)) => {
                        self.owe_for_joined(&session, &turn, prompter, Some(key));
                    }
                    (Addressed::Here(_), None) => {}
                }
            }
        }
        if let Some(by) = speaker {
            self.triggers.spoke(by, &query.params.session);
        }
        if by_owner {
            self.person_wrote_in(&session);
        }
        if let Some((mut keys, digest)) = keyed {
            keys.insert(digest.clone(), response.id.clone());
            let steer = response.id.clone();
            self.jobs
                .note_steer(&session.job, SentSteer { digest, steer });
        }
        // Its sender may be owed the turn's end, or a report.
        self.jobs.wait_saved(&session.job);
        Ok(response)
    }

    /// What a keyed steer to session `id`, which is not loaded, answers:
    /// the steer the latest turn of its job took under the key `digest` is
    /// of, when that turn took one, as for a steer sent again after the
    /// session unloaded; else `NotSteerable`, as no turn runs. A linked
    /// machine's is refused first when the session works outside `limit`'s
    /// folders.
    async fn steered_unloaded(
        &self,
        id: &rho_protocol::SessionId,
        digest: &KeyDigest,
        limit: Option<&SessionLimit>,
    ) -> Result<SessionSteerResponse, RpcError> {
        if let Some(limit) = limit {
            self.reached_by(id, limit).await?;
        }
        // A job under way may be the session's own, one a restart left
        // running until the daemon reloads the session.
        let job = match self.jobs.session_job(&parse_session(id)?) {
            SessionJob::Last(job) => Some(*job),
            SessionJob::Busy(job) => self.jobs.get(&job),
            SessionJob::New => None,
        };
        job.and_then(|job| steer_keys::sent_in(&job, digest))
            .map(|id| SessionSteerResponse { id })
            .ok_or_else(not_steerable)
    }

    /// Withdraws a steer the running turn has not applied yet, and answers
    /// with what became of it.
    pub(in crate::app::daemon_host) async fn unsteer(
        &self,
        params: SessionUnsteerParams,
    ) -> Result<SessionUnsteerResponse, RpcError> {
        let Some(session) = self.loaded_session(&params.session).await? else {
            return Err(not_steerable());
        };
        session.require(SessionCapability::Steer)?;
        let outcome = session.withdraw_steer(&params.id).await?;
        Ok(SessionUnsteerResponse { outcome })
    }
}

impl LoadedSession {
    /// Withdraws steer `id` if the running turn has not applied it yet, and
    /// says what became of it.
    pub(super) async fn withdraw_steer(&self, id: &SteerId) -> Result<UnsteerOutcome, RpcError> {
        match self.runtime {
            AgentRuntime::Rho => {}
            AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => return self.acp_steers.unsteer(id).map_err(acp_refused),
        }
        let id = SteeringId::from_string(id.as_str())
            .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "not a steer id"))?;
        let retraction = self
            .handle
            .retract(id.clone())
            .map_err(|error| refused(error, "withdraw the steer"))?;
        let retraction = retraction
            .await
            .map_err(|error| refused(SteerError::from_sdk(error), "withdraw the steer"))?;
        Ok(match retraction {
            SteeringRetraction::Retracted => {
                self.live().withdrawn(&id);
                UnsteerOutcome::Withdrawn
            }
            SteeringRetraction::Delivered => UnsteerOutcome::Delivered,
            SteeringRetraction::AlreadyApplied => UnsteerOutcome::Applied,
            SteeringRetraction::NotFound => UnsteerOutcome::NotFound,
        })
    }

    /// Stages `message`, which waits in the queue, for the turn under way to
    /// read, unless none is or it is not `turn`.
    pub(super) async fn stage_queued(
        self: &Arc<Self>,
        message: &Message,
        turn: &TurnId,
    ) -> Result<(), RpcError> {
        self.require(SessionCapability::Steer)?;
        let input = Prompt::parse(&message.content)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error.to_string()))?
            .person;
        let written_by = message.written_by.clone();
        let staging = Staging {
            expected: Some(turn),
            cap: message.grant.scope.max_mode,
            by_person: message.prompted_by() == PromptedBy::Person,
        };
        match self.runtime {
            AgentRuntime::Rho => {}
            AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => {
                let staged = |id: &SteerId| self.queue_staged(&message.turn, id);
                let undelivered = Undelivered::StaysQueued;
                return stage_acp(self, input, written_by, staging, undelivered, staged)
                    .map(|_| ());
            }
        }
        let key = row_key(&message.key, turn);
        let session = Arc::downgrade(self);
        let (read, by) = (message.turn.clone(), turn.clone());
        let shown_as = user_message_id(&key);
        let model = message
            .about
            .as_deref()
            .map(|about| {
                PromptContext::about(about, &input)
                    .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error))
            })
            .transpose()?;
        // The checkpoint runs before the next model request. A withdrawn
        // message never reaches it, so it cannot become a reaction target.
        let owner = staging.owner_message(self, message.about.as_deref());
        let save = SteerSave {
            about: message.about.clone(),
            key: key.clone(),
            saved: Receipt::new(move || {
                if let Some(session) = session.upgrade() {
                    if let Some(chat) = &owner {
                        chat.owner_prompt(/*about*/ None);
                    }
                    session.queued_was_read(&read, &by, shown_as.clone());
                }
            }),
        };
        let (receipt, _) = staging.enqueue(self, || {
            self.handle
                .steer_with_save(input.clone(), model, written_by.clone(), Some(save))
                .map_err(|error| refused(error, "steer session"))
        })?;
        let id = receipt
            .await
            .map_err(|error| refused(SteerError::from_sdk(error), "steer session"))?;
        // First, so the turn can name the message as it shows it.
        self.queue_staged(&message.turn, &steer_to_wire(&id));
        if matches!(self.bot, Some(rho_bot::BotSession::Chat(_))) {
            self.send_staged_now(&message.turn);
        }
        self.handle.kept_accepted(&key, id.clone());
        self.live()
            .kept_steered(id, &input, written_by, message.about.clone(), key);
        Ok(())
    }
}

/// Stages `input`, written by `written_by` when the person did not, for the
/// running turn of `session`, and answers with the id it applies under. A
/// session an agent of another runtime runs takes it into its turn's run
/// ([`super::acp_steer`]).
async fn stage(
    session: &LoadedSession,
    input: UserInput,
    written_by: Option<MessageOrigin>,
    staging: Staging<'_>,
) -> Result<Staged, RpcError> {
    match session.runtime {
        AgentRuntime::Rho => {}
        // Its agent reads who wrote the steer; its clients see it as sent,
        // and are not told who wrote it.
        AgentRuntime::ClaudeCli
        | AgentRuntime::Antigravity
        | AgentRuntime::Devin
        | AgentRuntime::Kiro => {
            let undelivered = Undelivered::SendAgain;
            return stage_acp(session, input, written_by, staging, undelivered, |_| {});
        }
    }
    let save = staging
        .owner_message(session, /*about*/ None)
        .map(|chat| SteerSave {
            key: rho_sessions::session::tree::MessageKey::new(format!(
                "steer-{}",
                uuid::Uuid::new_v4()
            )),
            about: None,
            saved: Receipt::new(move || chat.owner_prompt(/*about*/ None)),
        });
    // A compaction can take the row before the first save. Match the applied
    // steer by id then, just as for a queued message.
    let key = save.as_ref().map(|save| save.key.clone());
    let (receipt, turn) = staging.enqueue(session, || {
        session
            .handle
            .steer_with_save(input.clone(), /*model*/ None, written_by.clone(), save)
            .map_err(|error| refused(error, "steer session"))
    })?;
    let id = receipt
        .await
        .map_err(|error| refused(SteerError::from_sdk(error), "steer session"))?;
    if let Some(key) = key {
        let slot = session.turn();
        if turn.is_some() && slot.active == turn {
            if let Some(processes) = session.native_processes() {
                processes.request_hand_over();
            }
        }
        drop(slot);
        session.handle.kept_accepted(&key, id.clone());
        session
            .live()
            .kept_steered(id.clone(), &input, written_by, /*about*/ None, key);
    } else {
        session.live().steered(id.clone(), &input, written_by);
    }
    Ok(Staged {
        steer: SessionSteerResponse {
            id: steer_to_wire(&id),
        },
        turn,
    })
}

/// [`stage`] for a session an agent of another runtime runs. `staged` hears
/// the steer's id before the turn can show it.
fn stage_acp(
    session: &LoadedSession,
    input: UserInput,
    written_by: Option<MessageOrigin>,
    staging: Staging<'_>,
    undelivered: Undelivered,
    staged: impl FnOnce(&SteerId),
) -> Result<Staged, RpcError> {
    let prompt = |input: &UserInput| {
        CliPrompt::from_user_input(input)
            .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error))
    };
    let shown = prompt(&input)?.to_wire_blocks();
    let content = prompt(&stamp_origin(input, written_by.as_ref()))?;
    let (id, turn) = staging.enqueue(session, || {
        let id = session
            .acp_steers
            .steer(content, shown, undelivered)
            .map_err(acp_refused)?;
        staged(&id);
        Ok(id)
    })?;
    Ok(Staged {
        steer: SessionSteerResponse { id },
        turn,
    })
}

/// A steer the session's running turn took.
struct Staged {
    steer: SessionSteerResponse,
    /// The turn that took it.
    turn: Option<TurnId>,
}

/// What decides whether a steer is staged, and what staging it says of the
/// turn that takes it.
#[derive(Clone, Copy)]
struct Staging<'a> {
    /// The only turn it may join.
    expected: Option<&'a TurnId>,
    /// The mode its sender's grant caps the turn's at.
    cap: Option<ModeCap>,
    /// Whether a person sent it, which makes the turn theirs.
    by_person: bool,
}

impl Staging<'_> {
    fn owner_message(
        &self,
        session: &LoadedSession,
        about: Option<&rho_protocol::PromptAbout>,
    ) -> Option<rho_bot::ChatSession> {
        match &session.bot {
            Some(rho_bot::BotSession::Chat(chat))
                if self.by_person && rho_bot::ChatSession::is_message(about) =>
            {
                Some(chat.clone())
            }
            _ => None,
        }
    }

    /// Holds the same lock as turn start and finish through the synchronous
    /// enqueue, never through the wait for a run's receipt. Neither the
    /// prompt gate nor the ACP inbox can switch to a later turn under this
    /// lock, so the turn a person's steer makes theirs is the one that
    /// takes it. It is theirs even when its run refuses the steer after:
    /// they turned to it. Returns the turn with what `enqueue` did.
    fn enqueue<T>(
        self,
        session: &LoadedSession,
        enqueue: impl FnOnce() -> Result<T, RpcError>,
    ) -> Result<(T, Option<TurnId>), RpcError> {
        let turn = session.turn();
        if self.expected.is_some() && turn.active.as_ref() != self.expected {
            return Err(RpcError::new(
                ErrorCode::NotSteerable,
                "the requested turn is no longer running",
            ));
        }
        if let Some(cap) = self.cap {
            mode_cap::refuse_running_above(session, cap)?;
        }
        let staged = enqueue()?;
        if self.by_person && turn.active.is_some() {
            session
                .jobs
                .person_joined(&session.job, PersonWaits::NextTurn);
        }
        Ok((staged, turn.active.clone()))
    }
}

/// The digest a steer of session `id` naming `key` is known by; an empty
/// key, or an id that names no session, is refused.
fn key_digest(id: &rho_protocol::SessionId, key: &IdempotencyKey) -> Result<KeyDigest, RpcError> {
    if key.as_str().is_empty() {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "the steer's idempotency key is empty",
        ));
    }
    Ok(KeyDigest::of(&parse_session(id)?, key))
}

/// The error a steer or unsteer answers while no model request is taking
/// input.
fn not_steerable() -> RpcError {
    RpcError::new(ErrorCode::NotSteerable, "no model request is taking input")
}

/// The error a steer or unsteer the session's turn refused answers:
/// `NotSteerable` once no model request takes input, else `SteerRefused`
/// saying it could not `action`, and why.
fn refused(error: SteerError, action: &str) -> RpcError {
    match error {
        SteerError::NotRunning => not_steerable(),
        SteerError::Refused(error) => RpcError::new(
            ErrorCode::SteerRefused,
            format!("could not {action}: {error}"),
        ),
    }
}

/// The error a steer or unsteer of an agent of another runtime's turn
/// answers: `NotSteerable` once no turn takes it, else `SteerRefused`
/// naming the limit it hit.
fn acp_refused(error: AcpSteerError) -> RpcError {
    match error {
        AcpSteerError::NoTurn => not_steerable(),
        AcpSteerError::QueueFull => RpcError::new(
            ErrorCode::SteerRefused,
            format!(
                "could not steer session: the running turn holds {STEER_SLOTS} steers the agent has not taken, its limit; wait for it to take one"
            ),
        ),
    }
}
