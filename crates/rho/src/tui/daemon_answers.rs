//! Answers the followed session's input requests from the TUI (#1667),
//! with the approval prompt, the plan-approval questionnaire, the
//! questionnaire, and the secret prompt ([`super::daemon_asks`]).
//!
//! The TUI shows one request at a time, oldest first; the rest wait. Each
//! prompt replies over a channel, read once the person's input is handled
//! ([`App::answer_daemon_input`]), and the reply goes to the daemon as
//! `rho/session/answer`. A request another client answered, the turn
//! withdrew, or the daemon answered at its timeout closes its prompt with a
//! notice ([`App::close_daemon_input`]).
//!
//! Keys reach the prompt while the TUI follows the session's turn
//! (`daemon_turn`): a session waits for input only while a turn runs, and
//! the job's `waiting_for_input` state keeps the TUI following it, whoever
//! started the turn.
//!
//! A question with a timeout counts down to the daemon's own answer, from
//! when the daemon starts its clock: one queued behind an older request
//! waits for `input_timeout_started`. Once the person touches its form,
//! which pauses the countdown, the TUI holds the request
//! (`rho/session/hold`) so the daemon waits for them, as the protocol asks
//! of a client.

use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures_util::FutureExt;
use rho_protocol::{
    display::{Presentation, ToolCard, ToolHeader},
    InputAnswer, InputAsker, InputRequest, InputRequestId, InputTimeout, JobSummary, SessionId,
};
use rho_sdk::{ApprovalDecision, HostInputRequest, ToolCallId};
use tokio::sync::oneshot;

use super::{
    daemon_asks::{approval_answer, plan_answer, questions_answer, secret_answer, DaemonPrompt},
    questionnaire::Attention,
    secret_ask::SecretReply,
    App, ComposerMode, DefaultTerminal, Entry, QuestionAnswerRequest, QuestionnaireCancelReason,
    QuestionnaireReply, QuestionnaireResponseChannel,
};
use crate::app::bot::asked_by_bot;
use rho_other_agents::permission::PermissionMode;

/// The daemon input request the TUI shows, and those waiting behind it.
#[derive(Default)]
pub(super) struct DaemonAnswers {
    shown: Option<Shown>,
    waiting: VecDeque<InputRequest>,
}

impl DaemonAnswers {
    fn queue(&mut self, request: InputRequest) {
        let place = self.waiting.partition_point(|open| open.id < request.id);
        self.waiting.insert(place, request);
    }
}

/// The request whose prompt is open.
struct Shown {
    id: InputRequestId,
    /// The call of this session's turn that asks, if one does.
    call: Option<ToolCallId>,
    reply: Reply,
    /// Whether the request still times out, so the person's first touch of
    /// its form holds it.
    times_out: bool,
    /// The request, if the bot asks it, to show it again after another.
    asked_by_bot: Option<InputRequest>,
}

/// Where the open prompt replies.
enum Reply {
    Approval(oneshot::Receiver<ApprovalDecision>),
    PlanApproval {
        reply: oneshot::Receiver<QuestionnaireReply>,
        modes: Vec<PermissionMode>,
    },
    Questions(oneshot::Receiver<QuestionnaireReply>),
    Secret(oneshot::Receiver<SecretReply>),
}

/// What the person did at the open prompt.
enum Reaction {
    Answer(InputAnswer),
    /// The prompt closed without a reply: another client may answer.
    Nothing,
}

impl App {
    /// Puts `request` to the person once no older request's prompt is open.
    /// Requests wait in id order, which is the order the daemon opened them
    /// in, so one shown again after a failed answer keeps its place.
    pub(super) async fn ask_daemon_input(&mut self, request: InputRequest) {
        // What the bot asks can wait for days, and a turn can't.
        if asked_by_bot(&request.ask).is_none() {
            let shown = self.daemon_answers.shown.as_mut();
            if let Some(of_bot) = shown.and_then(|shown| shown.asked_by_bot.take()) {
                self.withdraw_daemon_prompt();
                self.daemon_answers.queue(of_bot);
            }
        }
        self.daemon_answers.queue(request);
        self.show_next_daemon_input().await;
    }

    /// Closes request `id`'s prompt, or drops it from those waiting, and
    /// says how it closed; then shows the next.
    pub(super) async fn close_daemon_input(&mut self, id: InputRequestId, notice: String) {
        if self
            .daemon_answers
            .shown
            .as_ref()
            .is_some_and(|shown| shown.id == id)
        {
            self.withdraw_daemon_prompt();
            if self.daemon_turn_runs() {
                self.set_status("running");
            }
        } else {
            self.daemon_answers
                .waiting
                .retain(|request| request.id != id);
        }
        self.insert_entry(&Entry::Notice(notice));
        self.show_next_daemon_input().await;
        if !self.daemon_turn_runs() {
            self.report_resting_herdr_state().await;
        }
    }

    /// Request `id` no longer times out: its countdown stops.
    pub(super) fn daemon_input_held(&mut self, id: InputRequestId) {
        if let Some(request) = self
            .daemon_answers
            .waiting
            .iter_mut()
            .find(|request| request.id == id)
        {
            request.timeout = None;
        }
        let Some(shown) = self
            .daemon_answers
            .shown
            .as_mut()
            .filter(|shown| shown.id == id)
        else {
            return;
        };
        shown.times_out = false;
        if let ComposerMode::Questionnaire(questionnaire) = self.input_ui.request_or_composer_mut()
        {
            questionnaire.pause_timeout();
        }
    }

    /// Question `id` moved to `held_by`, a session, or the person: its
    /// form, when open, asks the person, or says which session it asks.
    pub(super) async fn daemon_input_holder_changed(
        &mut self,
        id: InputRequestId,
        held_by: Option<SessionId>,
    ) {
        if let Some(request) = self
            .daemon_answers
            .waiting
            .iter_mut()
            .find(|request| request.id == id)
        {
            request.set_held_by(held_by.clone());
        }
        if self
            .daemon_answers
            .shown
            .as_ref()
            .is_none_or(|shown| shown.id != id)
        {
            return;
        }
        match held_by {
            Some(holder) => self.set_status(asking_session(Some(&holder))),
            None => self.ask_user_for_questionnaire().await,
        }
    }

    /// Request `id`'s queued clock started: the daemon answers it at
    /// `deadline_ms`, so its form, when open, counts down to then.
    pub(super) fn daemon_input_timeout_started(&mut self, id: InputRequestId, deadline_ms: u64) {
        let waiting = self.daemon_answers.waiting.iter_mut();
        if let Some(timeout) = waiting
            .filter(|request| request.id == id)
            .find_map(|request| request.timeout.as_mut())
        {
            timeout.start(deadline_ms);
        }
        let shown = self.daemon_answers.shown.as_ref();
        if !shown.is_some_and(|shown| shown.id == id && shown.times_out) {
            return;
        }
        if let ComposerMode::Questionnaire(questionnaire) = self.input_ui.request_or_composer_mut()
        {
            questionnaire.start_countdown(remaining_until(deadline_ms), Instant::now());
        }
    }

    /// Closes every daemon request's prompt unanswered, as once the TUI
    /// stops following the session's turn: those still open are left to
    /// other clients.
    pub(super) fn drop_daemon_inputs(&mut self) {
        self.withdraw_daemon_prompt();
        self.daemon_answers.waiting.clear();
    }

    /// Whether a `questionnaire` call asks the open questions, whose card
    /// shows their answers once the call ends.
    pub(super) fn shown_questions_have_card(&self) -> bool {
        let shown = self.daemon_answers.shown.as_ref();
        let card = shown
            .and_then(|shown| shown.call.as_ref())
            .and_then(|call| self.turn.tool_calls().running.get(call))
            .map(|entry| &entry.presentation);
        card.is_some_and(is_questions)
    }

    /// Sends the open prompt's reply to the daemon once the person gave it,
    /// or holds its request once they started on it, then shows the next
    /// waiting request; run after each terminal event the running turn
    /// handles.
    pub(super) async fn answer_daemon_input(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match self.take_daemon_reaction() {
            None => self.hold_touched_daemon_input(terminal).await?,
            Some((id, Reaction::Answer(answer))) => {
                self.info.session.daemon.answer(id, answer).await;
                self.show_taken_daemon_views(terminal).await?;
            }
            Some((_, Reaction::Nothing)) => {}
        }
        self.show_next_daemon_input().await;
        Ok(())
    }

    /// [`Self::answer_daemon_input`] while no turn runs, when the open
    /// prompt is a subagent's question. Returns whether the prompt shown
    /// changed.
    pub(super) async fn answer_idle_daemon_input(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let shown = |app: &Self| app.daemon_answers.shown.as_ref().map(|shown| shown.id);
        let before = shown(self);
        self.answer_daemon_input(terminal).await?;
        let changed = shown(self) != before;
        if changed {
            self.report_resting_herdr_state().await;
        }
        Ok(changed)
    }

    /// Holds the open request once the person touched its form, which
    /// pauses its countdown.
    async fn hold_touched_daemon_input(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let touched = self.questionnaire_timeout_paused();
        let Some(id) = self
            .daemon_answers
            .shown
            .as_ref()
            .filter(|shown| shown.times_out && touched)
            .map(|shown| shown.id)
        else {
            return Ok(());
        };
        // A failed hold leaves the daemon's deadline running, so the next
        // touch tries again.
        if self.info.session.daemon.hold(id).await {
            if let Some(shown) = self.daemon_answers.shown.as_mut() {
                shown.times_out = false;
            }
        }
        self.show_taken_daemon_views(terminal).await
    }

    /// What the person did at the open prompt, once they did something;
    /// the prompt is then no longer shown.
    fn take_daemon_reaction(&mut self) -> Option<(InputRequestId, Reaction)> {
        let shown = self.daemon_answers.shown.as_mut()?;
        let reaction = match &mut shown.reply {
            Reply::Approval(reply) => match reply.now_or_never()? {
                Ok(decision) => Reaction::Answer(approval_answer(decision)),
                Err(_) => Reaction::Nothing,
            },
            Reply::PlanApproval { reply, modes } => {
                // Dismissed, it says no more than its own refusal.
                let dismissed = InputAnswer::KeepPlanning { feedback: None };
                questionnaire_reaction(reply.now_or_never()?, dismissed, |response| {
                    plan_answer(response, modes)
                })
            }
            Reply::Questions(reply) => questionnaire_reaction(
                reply.now_or_never()?,
                InputAnswer::Dismiss,
                questions_answer,
            ),
            Reply::Secret(reply) => match reply.now_or_never()? {
                Ok(reply) => Reaction::Answer(secret_answer(reply)),
                Err(_) => Reaction::Nothing,
            },
        };
        let id = shown.id;
        self.daemon_answers.shown = None;
        Some((id, reaction))
    }

    /// Opens the oldest waiting request's prompt while none is open. One
    /// the TUI cannot show says so, and is left to other clients. With no
    /// turn running, a subagent's question waits for the message box or
    /// the cards, and shows once the loop finds one: it must not replace an
    /// open picker. What the bot asks always does.
    async fn show_next_daemon_input(&mut self) {
        // Even a turn started elsewhere must not redirect management-key input.
        if matches!(self.input_ui.composer(), ComposerMode::ProxyMonitor(_)) {
            return;
        }
        let composer_free = self.input_ui.composer().lets_request_wait();
        let of_turn = |request: &InputRequest| asked_by_bot(&request.ask).is_none();
        let turn_waits = self.daemon_turn_runs() && self.daemon_answers.waiting.iter().any(of_turn);
        if !turn_waits && !composer_free {
            return;
        }
        while self.daemon_answers.shown.is_none() {
            let waiting = &mut self.daemon_answers.waiting;
            let next = waiting.iter().position(of_turn).unwrap_or(0);
            let Some(request) = waiting.remove(next) else {
                return;
            };
            let shown = match DaemonPrompt::of(&request) {
                Ok(prompt) => self.open_daemon_prompt(&request, prompt).await,
                Err(error) => Err(error),
            };
            match shown {
                Ok(reply) => {
                    let of_bot = asked_by_bot(&request.ask).is_some();
                    self.daemon_answers.shown = Some(Shown {
                        id: request.id,
                        call: request
                            .tool_call
                            .as_ref()
                            .filter(|_| request.asker == InputAsker::Turn)
                            .and_then(|call| ToolCallId::from_string(call.as_str()).ok()),
                        reply,
                        times_out: request.timeout.is_some(),
                        asked_by_bot: of_bot.then_some(request),
                    });
                }
                Err(error) => self.insert_entry(&Entry::Error(format!(
                    "could not show the request: {error}"
                ))),
            }
        }
    }

    async fn open_daemon_prompt(
        &mut self,
        request: &InputRequest,
        prompt: DaemonPrompt,
    ) -> Result<Reply, String> {
        match prompt {
            DaemonPrompt::Approval(prompt) => {
                let (sender, reply) = oneshot::channel();
                self.open_replying_approval(prompt, sender).await;
                Ok(Reply::Approval(reply))
            }
            DaemonPrompt::PlanApproval { form, plan, modes } => {
                let reply = self
                    .open_daemon_questionnaire(
                        form,
                        Some(plan),
                        /*timeout*/ None,
                        Attention::User,
                    )
                    .await?;
                Ok(Reply::PlanApproval { reply, modes })
            }
            DaemonPrompt::Questions(form) => {
                let attention = if request.for_person() {
                    Attention::User
                } else {
                    Attention::Session
                };
                let reply = self
                    .open_daemon_questionnaire(
                        form,
                        /*plan*/ None,
                        request.timeout.as_ref(),
                        attention,
                    )
                    .await
                    .map(Reply::Questions);
                if reply.is_ok() && attention == Attention::Session {
                    self.set_status(asking_session(request.held_by.as_ref()));
                }
                reply
            }
            DaemonPrompt::Secret(ask) => {
                let (sender, reply) = oneshot::channel();
                self.open_secret_ask(ask, sender).await;
                Ok(Reply::Secret(reply))
            }
        }
    }

    /// Opens the questionnaire for `form`, the approval of `plan` when there
    /// is one, asking for `attention`, counting down to `timeout`'s
    /// deadline, when the daemon answers it itself.
    async fn open_daemon_questionnaire(
        &mut self,
        form: HostInputRequest,
        plan: Option<String>,
        timeout: Option<&InputTimeout>,
        attention: Attention,
    ) -> Result<oneshot::Receiver<QuestionnaireReply>, String> {
        let (sender, reply) = oneshot::channel();
        self.open_questionnaire(QuestionAnswerRequest {
            request: form,
            response: QuestionnaireResponseChannel::new(sender),
            notice: None,
            plan,
            attention,
        })
        .await
        .map_err(|error| error.to_string())?;
        if let (Some(timeout), ComposerMode::Questionnaire(questionnaire)) =
            (timeout, self.input_ui.request_or_composer_mut())
        {
            match timeout.running_deadline_ms() {
                Some(deadline_ms) => questionnaire
                    .count_down_to_fallback(remaining_until(deadline_ms), Instant::now()),
                None => questionnaire.wait_for_countdown(),
            }
        }
        Ok(reply)
    }

    /// Asks the user for the open question its starter was given once `jobs`
    /// list it as theirs again: a turn of the starter ended without
    /// answering it, or the starter is gone. The fallback for a daemon
    /// without [`rho_protocol::DaemonFeature::HeldQuestions`], which tells
    /// no event when that happens (see [`Self::daemon_input_holder_changed`]).
    pub(super) async fn ask_for_returned_question(&mut self, jobs: &[JobSummary]) {
        let (Some(shown), Some(session)) =
            (&self.daemon_answers.shown, self.info.session.daemon.id())
        else {
            return;
        };
        let returned = jobs
            .iter()
            .filter(|job| {
                job.session
                    .as_ref()
                    .is_some_and(|id| id.as_str() == session)
            })
            .filter_map(|job| job.live.as_ref())
            .flat_map(|live| &live.inputs)
            .any(|request| request.id == shown.id && request.for_person());
        if returned {
            self.ask_user_for_questionnaire().await;
        }
    }

    /// Closes the open prompt, if any, unanswered.
    fn withdraw_daemon_prompt(&mut self) {
        let Some(shown) = self.daemon_answers.shown.take() else {
            return;
        };
        match shown.reply {
            Reply::Approval(_) => self.withdraw_approval(),
            Reply::PlanApproval { .. } | Reply::Questions(_) => self.withdraw_questionnaire(),
            Reply::Secret(_) => self.withdraw_secret_ask(),
        }
    }
}

/// What a questionnaire's `reply` comes to: `dismissed`, or its answers read
/// by `answer`.
fn questionnaire_reaction(
    reply: Result<QuestionnaireReply, oneshot::error::RecvError>,
    dismissed: InputAnswer,
    answer: impl FnOnce(&rho_sdk::HostInputResponse) -> InputAnswer,
) -> Reaction {
    match reply {
        Ok(QuestionnaireReply::Answer(response)) => Reaction::Answer(answer(&response)),
        Ok(QuestionnaireReply::Cancelled(QuestionnaireCancelReason::UserCancelled)) => {
            Reaction::Answer(dismissed)
        }
        Ok(QuestionnaireReply::Cancelled(QuestionnaireCancelReason::UiUnavailable)) | Err(_) => {
            Reaction::Nothing
        }
    }
}

/// The time left until `deadline_ms`, Unix time in milliseconds, as input
/// request deadlines count it.
fn remaining_until(deadline_ms: u64) -> Duration {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        });
    Duration::from_millis(deadline_ms.saturating_sub(now_ms))
}

/// The status line of a question a session holds, `holder`, or, from a
/// daemon that names none, the session that started this one.
fn asking_session(holder: Option<&SessionId>) -> String {
    match holder {
        Some(holder) => format!("asking session {holder}; you can answer too"),
        None => "asking the session that started this one; you can answer too".into(),
    }
}
/// Whether `card` is of a `questionnaire` call, which shows the answers once
/// the call ends.
pub(super) fn is_questions(card: &Presentation) -> bool {
    matches!(
        card,
        Presentation::Card(ToolCard {
            header: ToolHeader::Call { verb, .. },
            ..
        }) if verb == crate::questionnaire::TOOL_NAME
    )
}
