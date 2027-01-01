//! A session's open input requests (#1660): the approvals, plan approvals,
//! secret asks, and questions its turn waits on a person for, the requests its
//! subagents make (see `child_inputs`), and those it asks without waiting
//! (see `self_questions`), in the daemon rather than in any client.
//!
//! Whoever asks opens and withdraws requests through its events; any client
//! answers one with `rho/session/answer`. An agent may answer a question,
//! never an approval nor a question only the user may answer: the session
//! that started this one with `rho/session/answer_question`, and an agent
//! outside any session with `rho/session/answer_question_by_agent` (see
//! `answer_question`). The first answer
//! takes the request out, so a later one finds it gone. Nothing answers a request
//! because a client left: one with nobody attached stays open until someone
//! answers it or the turn withdraws it.
//!
//! The one exception is the user's own: unless they turned `[questionnaire]
//! timeout_seconds` off, a question whose agent offered fallback answers
//! times out, and the daemon answers it with them, unless a client answers
//! it first or holds it, as a client does once its user starts on it.
//!
//! Clients show the oldest open request, so a question's clock starts only
//! once it is the oldest: one queued behind another waits, its timeout
//! [`wire::InputTimeout::queued`], until the requests before it close, and
//! then gets its whole timeout ([`Inputs::start_front_clock`]).
//!
//! In Auto, the bot's work has nobody there until its person takes it over:
//! a question of its that would wait for them is declined and never opens.

use std::{
    collections::{btree_map::Entry, BTreeMap},
    sync::{Arc, PoisonError, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rho_protocol::{
    self as wire, ErrorCode, InputAnswer, InputRequestId, QuestionAnswer, Resolution, RpcError,
};
use rho_sdk::{
    ApprovalDecision, HostInputId, HostInputRefusal, HostInputRequest, HostInputResponse,
    HostInputSource, ToolCallId,
};
use tokio::sync::mpsc;

use rho_other_agents::permission::PermissionMode;
use rho_other_agents::question_id::QuestionId;
use rho_sessions::tools::{
    plan_exit::PlanExitDecision,
    request_secret::{SecretOutcome, SecretTarget},
};
use rho_sessions::{
    app::session_runtime::{ApprovalId, PlanApprovalId, SecretAskId, SessionEvent, TurnControl},
    permission_policy::{Away, DENIED_BY_USER},
};

use super::{
    super::jobs::{HeldBy, JobEvent, PersonWaits},
    LoadedSession,
};

mod asks;
mod bot_approvals;
mod child_approvals;

pub(super) use asks::agent_approval;
pub(super) use bot_approvals::Answered;

/// The requests a session's turn has open, by the id clients know them by.
pub(super) struct Inputs {
    /// How long a question with fallback answers waits before the daemon
    /// answers it with them: the session's `[questionnaire]
    /// timeout_seconds`, unless the user turned it off.
    question_timeout: Option<Duration>,
    /// Whether nobody is there to answer: a question that would wait for them
    /// is declined instead.
    pub(super) away: Away,
    /// The id of the session's next request. Ids are never reused within
    /// the session: each load starts where the last left off, as its job
    /// saved it ([`LoadedSession::change_inputs`]).
    next: InputRequestId,
    open: BTreeMap<InputRequestId, Open>,
    /// What the machine's bot asks here (see [`bot_approvals`]).
    bot_approvals: BTreeMap<InputRequestId, bot_approvals::Open>,
    /// What attached clients learn of the changes since the last
    /// [`Self::take_events`].
    events: Vec<wire::SessionEvent>,
    /// Answers accepted but not yet handed to their turns: they go after
    /// clients learn of them ([`Self::send_answers`]), so nothing the turn
    /// does with an answer reaches clients before the answer does.
    answers: Vec<(mpsc::UnboundedSender<TurnControl>, TurnControl)>,
    /// Timeouts started since the last [`Self::take_timeouts`]: each request
    /// times out after its duration unless it closes or is held first.
    timeouts: Vec<(InputRequestId, Duration)>,
}

/// What an open request gets if nobody answers it in time.
struct Timeout {
    answer: TurnControl,
    clock: Clock,
}

/// Whether a timeout's clock runs.
enum Clock {
    /// Waits for the requests before it to close, then runs this long.
    Queued(Duration),
    /// Runs: a timer answers the request at its deadline.
    Running,
}

/// One open request, and where its answer goes. The runtime's ids are
/// unique only within the model turn that asked, which `control` names.
struct Open {
    /// The answer channel of whoever asked.
    control: mpsc::UnboundedSender<TurnControl>,
    asker: Asker,
    waiting: Waiting,
    /// What the turn gets if the request times out; `None` when it has no
    /// timeout or a client held it.
    timeout: Option<Timeout>,
    /// What clients were told it asks, which an answer's fingerprint is
    /// checked against ([`Inputs::check_fingerprint`]).
    ask: wire::Ask,
}

/// Whose request it is, which says what ends it unanswered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Asker {
    /// The turn under way: its end withdraws the request, and the job
    /// waits for input while it is open.
    Turn,
    /// A subagent, which outlives the turn that started it. No turn waits
    /// on it; a stop withdraws its approvals but not its questions.
    Subagent(wire::SubagentRef),
    /// The session itself, asking question `0` without waiting (see
    /// `self_questions`): only an answer ends the request, and no turn
    /// waits on it.
    Session(QuestionId),
}

impl Asker {
    /// What a person who answered the request with no turn under way waits
    /// for: a subagent takes its answer itself, and any other the next turn.
    pub(super) fn answer_waits_for(&self) -> PersonWaits {
        match self {
            Self::Subagent(_) => PersonWaits::Result,
            Self::Turn | Self::Session(_) => PersonWaits::NextTurn,
        }
    }
}

/// A request as the runtime knows it, with what checking an answer needs.
enum Waiting {
    Approval(ApprovalId),
    Plan {
        id: PlanApprovalId,
        modes: Vec<PermissionMode>,
    },
    Question {
        id: HostInputId,
        request: HostInputRequest,
    },
    /// A secret: the daemon puts the answer where its target says itself,
    /// so only that it did reaches the turn ([`Inputs::begin_secret`]).
    Secret(AskedSecret),
}

/// Which secret a secret ask names, and whether a value given for it is
/// being stored.
struct AskedSecret {
    id: SecretAskId,
    target: SecretTarget,
    storing: bool,
}

impl Inputs {
    /// No requests open yet; the first to open gets id `next`. Questions
    /// with fallback answers time out after `question_timeout`, or never
    /// with `None`.
    pub(super) fn new(question_timeout: Option<Duration>, next: InputRequestId) -> Self {
        Self {
            question_timeout,
            away: Away::default(),
            next,
            open: BTreeMap::new(),
            bot_approvals: BTreeMap::new(),
            events: Vec::new(),
            answers: Vec::new(),
            timeouts: Vec::new(),
        }
    }

    /// Whether open request `id` is a question only the user may answer
    /// ([`rho_sdk::HostInputRequest::is_user_only`]).
    fn is_user_only(&self, id: InputRequestId) -> bool {
        self.open.get(&id).is_some_and(|open| {
            matches!(&open.waiting, Waiting::Question { request, .. } if request.is_user_only())
        })
    }

    /// The id the next request to open gets.
    pub(super) fn next_id(&self) -> InputRequestId {
        self.next
    }

    /// Commit the batch while the requests are still locked. Withdrawals of
    /// older requests stand even when we cannot publish the new ones.
    fn commit(&mut self, session: &LoadedSession) -> Result<(), String> {
        if !self
            .events
            .iter()
            .any(|event| matches!(event, wire::SessionEvent::InputRequested { .. }))
        {
            return Ok(());
        }
        let Err(error) = session
            .jobs
            .set_next_input_request(&session.job, self.next_id())
        else {
            return Ok(());
        };
        let message = format!("Rho could not save the input request ({error}). No decision was made. Check storage and try again.");
        self.events.retain(|event| {
            let wire::SessionEvent::InputRequested { request } = event else {
                return true;
            };
            self.bot_approvals.remove(&request.id);
            if let Some(open) = self.open.remove(&request.id) {
                if open.asker == Asker::Turn {
                    self.answers.push((
                        open.control,
                        TurnControl::HostFailed {
                            message: message.clone(),
                        },
                    ));
                }
            }
            false
        });
        self.timeouts.retain(|(id, _)| self.open.contains_key(id));
        self.events.push(wire::SessionEvent::Notice {
            text: message.clone(),
        });
        Err(message)
    }

    /// Whether the turn waits on a person.
    pub(super) fn waiting(&self) -> bool {
        self.open.values().any(|open| open.asker == Asker::Turn)
    }

    /// Whether the turn waits on a person to approve something, as what a
    /// call does or a plan, which its mode decides.
    fn waiting_for_approval(&self) -> bool {
        self.open.values().any(|open| {
            open.asker == Asker::Turn
                && match open.waiting {
                    Waiting::Approval(_) | Waiting::Plan { .. } => true,
                    Waiting::Question { .. } | Waiting::Secret(_) => false,
                }
        })
    }

    /// What attached clients learn of the changes since the last call.
    pub(super) fn take_events(&mut self) -> Vec<wire::SessionEvent> {
        std::mem::take(&mut self.events)
    }

    /// The timeouts started since the last call, for the caller to run:
    /// [`Self::time_out`] each request once its duration passes.
    pub(super) fn take_timeouts(&mut self) -> Vec<(InputRequestId, Duration)> {
        std::mem::take(&mut self.timeouts)
    }

    /// Hands the answers accepted since the last call to their turns.
    pub(super) fn send_answers(&mut self) {
        for (control, answer) in self.answers.drain(..) {
            // A turn that ended since takes no answer, as one that withdrew
            // the request at the same moment ignores it.
            let _ = control.send(answer);
        }
    }

    /// Opens or withdraws the request `event` names, if any, for `asker`,
    /// whose answers go to `control`, at `now`.
    pub(super) fn note(
        &mut self,
        asker: Asker,
        control: &mpsc::UnboundedSender<TurnControl>,
        event: &SessionEvent,
        now: SystemTime,
    ) {
        let (waiting, ask, tool_call) = match event {
            SessionEvent::ApprovalRequested { id, request } => (
                Waiting::Approval(*id),
                wire::Ask::Approval(asks::approval(request)),
                request.tool_call_id(),
            ),
            SessionEvent::PlanApprovalRequested { id, request } => (
                Waiting::Plan {
                    id: *id,
                    modes: request.targets.clone(),
                },
                asks::plan_approval(request),
                Some(&request.call_id),
            ),
            SessionEvent::QuestionAsked {
                id,
                call_id,
                request,
            } => (
                Waiting::Question {
                    id: id.clone(),
                    request: request.clone(),
                },
                asks::question(request),
                call_id.as_ref(),
            ),
            SessionEvent::SecretRequested { id, request } => (
                Waiting::Secret(AskedSecret {
                    id: *id,
                    target: request.target.clone(),
                    storing: false,
                }),
                asks::secret(request),
                Some(&request.call_id),
            ),
            SessionEvent::SecretWithdrawn { id } => {
                return self.withdraw(
                    control,
                    |waiting| matches!(waiting, Waiting::Secret(open) if open.id == *id),
                );
            }
            SessionEvent::ApprovalWithdrawn { id } => {
                return self.withdraw_approval(control, *id);
            }
            SessionEvent::PlanApprovalWithdrawn { id } => {
                return self.withdraw(
                    control,
                    |waiting| matches!(waiting, Waiting::Plan { id: open, .. } if open == id),
                );
            }
            SessionEvent::QuestionWithdrawn { id } => {
                return self.withdraw_question(control, id);
            }
            SessionEvent::MessageInserted(_)
            | SessionEvent::TitleRequested(_)
            | SessionEvent::RunStarted { .. }
            | SessionEvent::Run(_)
            | SessionEvent::BoundaryApplied { .. }
            | SessionEvent::Notice { .. }
            | SessionEvent::Card(_)
            | SessionEvent::RunClosed
            | SessionEvent::RunFinished { .. } => return,
        };
        let tool_call = tool_call.map(wire_tool_call);
        self.open(asker, control, waiting, ask, tool_call, now);
    }

    /// Opens `request`, the session's own question `question`, whose
    /// answers go to `control`, at `now`. Returns the request's id.
    pub(super) fn open_own_question(
        &mut self,
        question: QuestionId,
        control: &mpsc::UnboundedSender<TurnControl>,
        request: &HostInputRequest,
        now: SystemTime,
    ) -> InputRequestId {
        let waiting = Waiting::Question {
            id: request.id().clone(),
            request: request.clone(),
        };
        let ask = asks::question(request);
        self.open(Asker::Session(question), control, waiting, ask, None, now)
    }

    /// The session's own question that open request `id` is, if it is one.
    pub(super) fn own_question(&self, id: InputRequestId) -> Option<&QuestionId> {
        match &self.open.get(&id)?.asker {
            Asker::Session(question) => Some(question),
            Asker::Turn | Asker::Subagent(_) => None,
        }
    }

    /// Opens the turn's approval `id` for a tool call of an agent on
    /// another runtime, `tool_call`, which `ask` describes: the agent runs
    /// its own tools, so the runtime has no [`rho_sdk::ApprovalRequest`]
    /// for it. Its answer goes to `control` as Rho's approvals' do.
    pub(super) fn open_agent_approval(
        &mut self,
        control: &mpsc::UnboundedSender<TurnControl>,
        id: ApprovalId,
        ask: wire::ApprovalAsk,
        tool_call: wire::ToolCallId,
        now: SystemTime,
    ) {
        self.open(
            Asker::Turn,
            control,
            Waiting::Approval(id),
            wire::Ask::Approval(ask),
            Some(tool_call),
            now,
        );
    }

    /// Opens request `waiting`, shown as `ask` on `tool_call`'s card, for
    /// `asker`, whose answers go to `control`, at `now`. Returns its id.
    fn open(
        &mut self,
        asker: Asker,
        control: &mpsc::UnboundedSender<TurnControl>,
        waiting: Waiting,
        ask: wire::Ask,
        tool_call: Option<wire::ToolCallId>,
        now: SystemTime,
    ) -> InputRequestId {
        let id = self.next;
        // 2^64 requests are never opened, so the ids never wrap.
        self.next = InputRequestId(id.0 + 1);
        // Ids count up, so any request still open is older and shows first.
        let queued = !self.open.is_empty();
        // Only a question whose agent offered fallback answers times out,
        // and only when the session's questions do.
        let (wire_timeout, timeout) = match (&waiting, self.question_timeout) {
            (Waiting::Question { id: asked, request }, Some(after)) => request
                .timeout_fallback()
                .zip(asks::timeout(request, deadline_ms(now, after), queued))
                .map(|(fallback, wire_timeout)| {
                    let clock = if queued {
                        Clock::Queued(after)
                    } else {
                        self.timeouts.push((id, after));
                        Clock::Running
                    };
                    let answer = TurnControl::AnswerQuestion {
                        id: asked.clone(),
                        answer: Ok(fallback.clone()),
                    };
                    (wire_timeout, Timeout { answer, clock })
                }),
            (Waiting::Question { .. }, None)
            | (Waiting::Approval(_) | Waiting::Plan { .. } | Waiting::Secret(_), _) => None,
        }
        .unzip();
        if let (Waiting::Question { id: asked, .. }, None) = (&waiting, &timeout) {
            if self.away.is_now() {
                let answer = TurnControl::AnswerQuestion {
                    id: asked.clone(),
                    answer: Err(HostInputRefusal::Unattended),
                };
                self.answers.push((control.clone(), answer));
                return id;
            }
        }
        let (wire_asker, subagent) = match &asker {
            Asker::Turn => (wire::InputAsker::Turn, None),
            Asker::Subagent(subagent) => (wire::InputAsker::Subagent, Some(subagent.clone())),
            Asker::Session(_) => (wire::InputAsker::Session, None),
        };
        self.open.insert(
            id,
            Open {
                control: control.clone(),
                asker,
                waiting,
                timeout,
                ask: ask.clone(),
            },
        );
        self.events.push(wire::SessionEvent::InputRequested {
            request: Box::new(wire::InputRequest {
                id,
                ask,
                tool_call,
                timeout: wire_timeout,
                asker: wire_asker,
                subagent,
                told_starter: false,
                held_by: None,
            }),
        });
        id
    }

    /// Takes out question `id`, whose answers go to `control`, which its
    /// asker no longer waits for: a turn withdrew it, or a subagent stopped.
    pub(super) fn withdraw_question(
        &mut self,
        control: &mpsc::UnboundedSender<TurnControl>,
        id: &HostInputId,
    ) {
        self.withdraw(
            control,
            |waiting| matches!(waiting, Waiting::Question { id: open, .. } if open == id),
        );
    }

    /// Takes out the request of the model turn whose answers go to
    /// `control` that `asked` matches, which the turn no longer waits for.
    /// An answered request is already out.
    fn withdraw(
        &mut self,
        control: &mpsc::UnboundedSender<TurnControl>,
        asked: impl Fn(&Waiting) -> bool,
    ) {
        let found = self
            .open
            .iter()
            .find(|(_, open)| open.control.same_channel(control) && asked(&open.waiting))
            .map(|(&id, _)| id);
        if let Some(id) = found {
            self.open.remove(&id);
            self.events.push(resolved(id, Resolution::Withdrawn));
        }
    }

    /// Takes out every request the turn opened, for a turn that ended. Its
    /// runtime settles each before it ends, so this finds some only when
    /// the turn failed or its task stopped.
    pub(super) fn withdraw_turn(&mut self) {
        let (ended, kept) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|(_, open)| open.asker == Asker::Turn);
        self.open = kept;
        let ended: BTreeMap<_, _> = ended;
        for id in ended.into_keys() {
            self.events.push(resolved(id, Resolution::Withdrawn));
        }
    }

    /// Starts the clock of the oldest open request, the one clients show,
    /// if it is still queued: it now times out `now` plus its whole
    /// duration. Run after every change, so a request's clock starts as
    /// the last request before it closes.
    pub(super) fn start_front_clock(&mut self, now: SystemTime) {
        let Some((&id, open)) = self.open.iter_mut().next() else {
            return;
        };
        let Some(timeout) = &mut open.timeout else {
            return;
        };
        let Clock::Queued(after) = timeout.clock else {
            return;
        };
        timeout.clock = Clock::Running;
        self.timeouts.push((id, after));
        self.events.push(wire::SessionEvent::InputTimeoutStarted {
            id,
            deadline_ms: deadline_ms(now, after),
        });
    }

    /// Answers request `id` with its timeout's answer, if it is still open
    /// with a running timeout: a request answered, withdrawn, or held since
    /// is left as it is.
    pub(super) fn time_out(&mut self, id: InputRequestId) {
        let Entry::Occupied(mut open) = self.open.entry(id) else {
            return;
        };
        // Only a running clock has a timer; a held request has no timeout.
        let Some(Timeout { answer, .. }) = open
            .get_mut()
            .timeout
            .take_if(|timeout| matches!(timeout.clock, Clock::Running))
        else {
            return;
        };
        let Open { control, .. } = open.remove();
        if control.is_closed() {
            self.events.push(resolved(id, Resolution::Withdrawn));
            return;
        }
        self.events.push(resolved(id, Resolution::TimedOut));
        self.answers.push((control, answer));
    }

    /// Stops request `id`'s timeout for good, so it waits for an answer. A
    /// request without one, or already held, is left as it is.
    pub(super) fn hold(&mut self, id: InputRequestId) -> Result<(), RpcError> {
        if self.is_bot_approval(id) {
            return Ok(());
        }
        let open = self.open.get_mut(&id).ok_or_else(|| not_open(id))?;
        if open.timeout.take().is_some() {
            self.events.push(wire::SessionEvent::InputHeld { id });
        }
        Ok(())
    }

    /// Refuses an answer to request `id` that echoes `fingerprint`, the one
    /// a push carried for it, unless the request is open and still asks
    /// what that fingerprint names ([`crate::app::push::fingerprint`]): one
    /// that closed is not open, and an id a lost record let a later request
    /// take is a mismatch, which leaves that request as it is. An answer
    /// without a fingerprint, as from a client that saw the request, is not
    /// checked. Only the methods that take an answer call it, so nothing
    /// opens or closes between the check and the answer.
    fn check_fingerprint(
        &self,
        id: InputRequestId,
        fingerprint: Option<&wire::AskFingerprint>,
    ) -> Result<(), RpcError> {
        let Some(fingerprint) = fingerprint else {
            return Ok(());
        };
        let ask = self.ask(id).ok_or_else(|| not_open(id))?;
        if crate::app::push::fingerprint::of(ask).as_ref() == Some(fingerprint) {
            Ok(())
        } else {
            Err(RpcError::new(
                ErrorCode::FingerprintMismatch,
                format!(
                    "input request {id} asks something other than the notification showed, so it took nothing; show the session's open requests instead"
                ),
            ))
        }
    }

    /// Takes request `id` out with `answer`, for [`Self::send_answers`]
    /// to hand to the turn that waits for it. An answer the request does
    /// not take, or one echoing a `fingerprint` the request does not ask
    /// ([`Self::check_fingerprint`]), leaves it open. Returns whose request
    /// it was.
    pub(super) fn answer(
        &mut self,
        id: InputRequestId,
        answer: InputAnswer,
        fingerprint: Option<&wire::AskFingerprint>,
    ) -> Result<Asker, RpcError> {
        self.check_fingerprint(id, fingerprint)?;
        let open = self.open.get(&id).ok_or_else(|| not_open(id))?;
        if matches!(&open.waiting, Waiting::Secret(asked) if asked.storing) {
            return Err(storing(id));
        }
        let answer = control_for(&open.waiting, answer, HostInputSource::User)?;
        self.hand_over(id, answer, Resolution::Answered)
    }

    /// Takes question `id` out with `answer` from agent `by`, as
    /// [`Self::answer`] does a client's, with the answers' source `by`
    /// names: the saved tool result says who answered. Only a question
    /// takes it. An approval or a plan approval waits for a person, and so
    /// does a question only the user may answer
    /// ([`rho_sdk::HostInputRequest::is_user_only`]), as an MCP server's
    /// elicitation is: each is refused and left open. The caller checks
    /// that `by` may answer.
    pub(super) fn answer_question(
        &mut self,
        id: InputRequestId,
        answer: QuestionAnswer,
        by: AgentAnswerer,
    ) -> Result<(), RpcError> {
        if self.is_bot_approval(id) {
            return Err(not_a_question(id));
        }
        let open = self.open.get(&id).ok_or_else(|| not_open(id))?;
        let answer = match &open.waiting {
            Waiting::Question { request, .. } if request.is_user_only() => {
                return Err(invalid(format!(
                    "input request {id} is for the user alone: only a person answers it"
                )))
            }
            Waiting::Question { .. } => control_for(&open.waiting, answer.into(), by.source())?,
            Waiting::Approval(_) | Waiting::Plan { .. } | Waiting::Secret(_) => {
                return Err(not_a_question(id))
            }
        };
        self.hand_over(id, answer, by.resolution()).map(drop)
    }

    /// Marks secret ask `id` as storing the value a person gave, which the
    /// caller puts where the returned target says, then ends with
    /// [`Self::end_secret`]. It stays open meanwhile, refusing other
    /// answers, so it resolves only once the value is stored. Any other
    /// request, or one echoing a `fingerprint` the ask does not have
    /// ([`Self::check_fingerprint`]), is refused and left as it was.
    pub(super) fn begin_secret(
        &mut self,
        id: InputRequestId,
        fingerprint: Option<&wire::AskFingerprint>,
    ) -> Result<SecretTarget, RpcError> {
        self.check_fingerprint(id, fingerprint)?;
        let no_secret = || {
            invalid(format!(
                "input request {id} is not a secret ask: only a secret ask takes a secret"
            ))
        };
        if self.is_bot_approval(id) {
            return Err(no_secret());
        }
        let open = self.open.get_mut(&id).ok_or_else(|| not_open(id))?;
        let Waiting::Secret(asked) = &mut open.waiting else {
            return Err(no_secret());
        };
        if asked.storing {
            return Err(storing(id));
        }
        asked.storing = true;
        Ok(asked.target.clone())
    }

    /// Ends storing a value for secret ask `id`. A stored value answers it,
    /// and the turn learns only that it was stored; one the store refused
    /// leaves it open for another value or a decline. An ask the turn
    /// withdrew meanwhile is gone, and nothing happens. Returns whose ask it
    /// answered, if it did.
    pub(super) fn end_secret(&mut self, id: InputRequestId, stored: bool) -> Option<Asker> {
        let Some(Open {
            waiting: Waiting::Secret(asked),
            ..
        }) = self.open.get_mut(&id)
        else {
            return None;
        };
        if !stored {
            asked.storing = false;
            return None;
        }
        let answer = TurnControl::AnswerSecret {
            id: asked.id,
            outcome: SecretOutcome::Given,
        };
        // A turn that ended meanwhile finds it withdrawn instead.
        self.hand_over(id, answer, Resolution::Answered).ok()
    }

    /// Takes open request `id` out, resolved as `resolution`, for
    /// [`Self::send_answers`] to hand `answer` to whoever waits for it, and
    /// returns whose it was.
    fn hand_over(
        &mut self,
        id: InputRequestId,
        answer: TurnControl,
        resolution: Resolution,
    ) -> Result<Asker, RpcError> {
        let Open { asker, control, .. } = self.open.remove(&id).ok_or_else(|| not_open(id))?;
        // The model turn that asked ended, so nobody waits for the request;
        // its withdrawal may still be on the way, and will find it gone.
        if control.is_closed() {
            self.events.push(resolved(id, Resolution::Withdrawn));
            return Err(not_open(id));
        }
        self.events.push(resolved(id, resolution));
        self.answers.push((control, answer));
        Ok(asker)
    }
}

impl LoadedSession {
    /// Whether the session's turn waits on a person's approval.
    pub(super) fn waits_for_approval(&self) -> bool {
        let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        inputs.waiting_for_approval()
    }

    /// Changes the session's open input requests with `change`, tells
    /// attached clients what it opened and resolved, moves the job between
    /// running and waiting for input to match, and only then hands the
    /// turns the answers it accepted. All under the requests' lock, so
    /// clients see requests open and close, and the job's state follow
    /// them, in the order they happened, and before anything the turn does
    /// with an answer. Starts the clock of a request the change brought to
    /// the front, and the timeouts the change started. The next id is saved
    /// on the session's job before clients learn of the requests a change
    /// opened, so no later load, nor a later daemon, gives a request an id
    /// a client knew.
    pub(super) fn change_inputs<T>(self: &Arc<Self>, change: impl FnOnce(&mut Inputs) -> T) -> T {
        // A turn gets a save failure on its control channel. Other askers
        // take the result directly, since they share a channel across runs.
        self.update_inputs(change).0
    }

    pub(super) fn update_inputs<T>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Inputs) -> T,
    ) -> (T, Result<(), String>) {
        let mut inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        let was_waiting = inputs.waiting();
        let result = change(&mut inputs);
        let saved = inputs.commit(self);
        inputs.start_front_clock(SystemTime::now());
        let mut events = inputs.take_events();
        let mut questions = super::peer_wake::asked_questions(&events);
        // The starter could not answer a question for the user alone, so
        // it is told of none, as of no approval.
        questions.retain(|(id, _)| !inputs.is_user_only(*id));
        let owed = self.peer_wake.links.owed();
        // Nor one it may not answer: it did not start this session, or may
        // not act on sessions. One on another machine hears through its
        // outbox instead (see `remote_notices`), once the job follows.
        let told = owed
            .as_ref()
            .filter(|owed| !questions.is_empty() && owed.is_heard())
            .and_then(|owed| Some((owed, self.jobs.may_answer(&self.job, owed.starter()).ok()?)));
        if let Some((owed, starter_id)) = told {
            super::peer_wake::mark_told(&mut events, &questions, starter_id);
            let held_by = HeldBy {
                session: owed.starter().clone(),
                passed_by: None,
            };
            let requests = questions.iter().map(|(id, _)| *id);
            self.save_holders(&inputs, requests, Some(held_by));
        }
        // After the question is marked held (`held_by`), so one a session may
        // answer starts no push spell.
        self.publish_inputs(events);
        match (was_waiting, inputs.waiting()) {
            (false, true) => self.record(JobEvent::InputOpened),
            (true, false) => self.record(JobEvent::InputSettled),
            (false, false) | (true, true) => {}
        }
        // Once the job follows, so a starter that looks once told finds the
        // session waiting.
        if let Some((owed, _)) = told {
            let requests: Vec<_> = questions.iter().map(|(id, _)| *id).collect();
            owed.tell_questions(self.feed.name(), questions);
            owed.note_told(self, requests);
        } else {
            self.tell_remote_questions(&questions);
        }
        drop(owed);
        inputs.send_answers();
        for (id, after) in inputs.take_timeouts() {
            tokio::spawn(time_out(Arc::downgrade(self), id, after));
        }
        (result, saved)
    }
}

/// `after` past `now`, in Unix milliseconds; saturates, as no deadline
/// that far out is ever reached.
fn deadline_ms(now: SystemTime, after: Duration) -> u64 {
    now.checked_add(after)
        .and_then(|deadline| deadline.duration_since(UNIX_EPOCH).ok())
        .map_or(u64::MAX, |deadline| {
            u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX)
        })
}

fn resolved(id: InputRequestId, resolution: Resolution) -> wire::SessionEvent {
    wire::SessionEvent::InputResolved { id, resolution }
}

fn wire_tool_call(id: &ToolCallId) -> wire::ToolCallId {
    wire::ToolCallId::new(id.as_str())
}

pub(super) fn not_open(id: InputRequestId) -> RpcError {
    RpcError::new(
        ErrorCode::InputNotOpen,
        format!(
            "input request {id} is not open: another client answered it, it timed out, or the turn withdrew it"
        ),
    )
}

fn not_a_question(id: InputRequestId) -> RpcError {
    invalid(format!(
        "input request {id} is not a question: only a person answers an approval, a plan approval, or a secret ask"
    ))
}

/// A value given for secret ask `id` is being stored: it takes no other
/// answer meanwhile. Not `InputNotOpen`, which tells a client to forget the
/// request: it is still open, and stays open if the store fails.
fn storing(id: InputRequestId) -> RpcError {
    invalid(format!(
        "input request {id} is busy: the value given for it is being stored; answer it again if that fails"
    ))
}

pub(super) fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

/// What the turn gets for `answer` to the request `waiting`, answers given
/// by `source`, or why the request does not take it.
fn control_for(
    waiting: &Waiting,
    answer: InputAnswer,
    source: HostInputSource,
) -> Result<TurnControl, RpcError> {
    match waiting {
        Waiting::Approval(id) => {
            let decision = match answer {
                InputAnswer::AllowOnce => ApprovalDecision::AllowOnce,
                InputAnswer::AllowForSession => ApprovalDecision::AllowForSession,
                InputAnswer::Deny { reason } => ApprovalDecision::Deny {
                    reason: reason.unwrap_or_else(|| DENIED_BY_USER.to_owned()),
                },
                // Another kind of request's answer, or a kind a newer protocol
                // adds.
                _ => {
                    return Err(invalid(
                        "an approval takes allow_once, allow_for_session, or deny",
                    ))
                }
            };
            Ok(TurnControl::RespondApproval { id: *id, decision })
        }
        Waiting::Plan { id, modes } => {
            let answer = match answer {
                InputAnswer::ApprovePlan { mode, feedback } => {
                    let mode = PermissionMode::try_from(mode)
                        .ok()
                        .filter(|mode| modes.contains(mode))
                        .ok_or_else(|| invalid("the plan approval does not offer that mode"))?;
                    PlanExitDecision::approve(mode).with_feedback(feedback)
                }
                InputAnswer::KeepPlanning { feedback } => {
                    PlanExitDecision::keep_planning().with_feedback(feedback)
                }
                // Another kind of request's answer, or a kind a newer protocol
                // adds.
                _ => {
                    return Err(invalid(
                        "a plan approval takes approve_plan or keep_planning",
                    ))
                }
            };
            Ok(TurnControl::AnswerPlan { id: *id, answer })
        }
        Waiting::Secret(asked) => match answer {
            InputAnswer::Decline | InputAnswer::Dismiss => Ok(TurnControl::AnswerSecret {
                id: asked.id,
                outcome: SecretOutcome::Declined,
            }),
            // A value goes through `Inputs::begin_secret`, which stores it.
            // Another kind of request's answer, or a kind a newer protocol
            // adds.
            _ => Err(invalid(
                "a secret ask takes its value through `secret`, or decline or dismiss",
            )),
        },
        Waiting::Question { id, request } => {
            let answer = match answer {
                InputAnswer::Answers { answers } => Ok(answered(request, answers, source)?),
                InputAnswer::Decline => Err(HostInputRefusal::Declined),
                InputAnswer::Dismiss => Err(HostInputRefusal::Dismissed),
                // Another kind of request's answer, or a kind a newer protocol
                // adds.
                _ => return Err(invalid("a question takes answers, decline, or dismiss")),
            };
            Ok(TurnControl::AnswerQuestion {
                id: id.clone(),
                answer,
            })
        }
    }
}

/// The agent that answers a question rather than a person
/// ([`Inputs::answer_question`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentAnswerer {
    /// A session: the one that started the asking one, or the one holding
    /// its question (`rho/session/answer_question`).
    StartingSession,
    /// An agent outside any session, as an MCP client of `rho mcp serve`
    /// is (`rho/session/answer_question_by_agent`).
    Outside,
}

impl AgentAnswerer {
    fn source(self) -> HostInputSource {
        match self {
            Self::StartingSession => HostInputSource::Session,
            Self::Outside => HostInputSource::Agent,
        }
    }

    fn resolution(self) -> Resolution {
        match self {
            Self::StartingSession => Resolution::AnsweredBySession,
            Self::Outside => Resolution::AnsweredByAgent,
        }
    }
}

/// `source`'s `answers` to `request`, checked against its questions.
fn answered(
    request: &HostInputRequest,
    answers: BTreeMap<String, Vec<String>>,
    source: HostInputSource,
) -> Result<HostInputResponse, RpcError> {
    let response = answers.into_iter().fold(
        HostInputResponse::new().with_source(source),
        |response, (question, values)| response.answer(question, values),
    );
    request
        .validate(&response)
        .map_err(|error| invalid(format!("the answers do not fit the questions: {error}")))?;
    Ok(response)
}

/// Times out input request `id` of `session` after `after`, unless the
/// request closed or was held by then, or the daemon dropped the session.
async fn time_out(session: Weak<LoadedSession>, id: InputRequestId, after: Duration) {
    tokio::time::sleep(after).await;
    if let Some(session) = session.upgrade() {
        session.change_inputs(|inputs| inputs.time_out(id));
    }
}

#[cfg(test)]
#[path = "inputs_tests.rs"]
mod tests;
