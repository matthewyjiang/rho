//! Shows the person what waits for their yes (see `app::bot`): each question
//! is open, as a request of its own, in the private chat, wherever it came
//! up, for as long as the bot's record has it. So the chat is opened for one,
//! also after a restart.

use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

use rho_protocol::{
    display::{
        NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
        NotificationSubject, NotificationTone, NotificationVisibility,
    },
    ErrorCode, InputRequestId, Resolution, RpcError,
};

use super::{bot_work::NotOpened, engine::Engine, inputs::Answered, LoadedSession, Sessions};
use crate::app::daemon_http::device_pair::machine_name;
use rho_bot::paths::BotPlace;
use rho_bot::{BotSession, Bots, Ended, Refused, WorkSession};
use rho_sessions::{
    app::session_events::card,
    display_transcript::{DisplayRow, NotificationRow},
    hooks::Presence,
};

/// The wait before the next look while something is open: the chat may not
/// have opened, or a delete that failed took it out of the daemon.
const PAUSE: Duration = Duration::from_secs(60);

enum Decision {
    Owner { id: InputRequestId, allowed: bool },
    Direct,
}

impl Sessions {
    /// Keeps open just what waits, until the daemon starts stopping.
    pub(super) async fn show_bot_approvals(&self, bot: &Bots) {
        let mut retry_at = Instant::now();
        loop {
            // Before the look, so no change after it is missed.
            let changed = bot.changed();
            tokio::pin!(changed);
            let waiting = self.sync_bot_approvals(bot, &mut retry_at).await;
            let settled = waiting
                .iter()
                .map(|lead| Box::pin(lead.available_for_lead()));
            let retry_chat = !bot.open_approvals().is_empty()
                || waiting.is_empty() && !bot.requests(/*waiting*/ false).is_empty();
            let now = Instant::now();
            let next = if retry_at > now {
                retry_at
            } else {
                now + PAUSE
            };
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed => {}
                _ = async { futures_util::future::select_all(settled).await }, if !waiting.is_empty() => {}
                () = tokio::time::sleep_until(next), if retry_chat => {}
            }
        }
    }

    #[cfg(test)]
    pub(super) async fn show_bot_approvals_now(&self, bot: &Bots) -> Vec<Arc<LoadedSession>> {
        self.sync_bot_approvals(bot, &mut Instant::now()).await
    }

    async fn sync_bot_approvals(
        &self,
        bot: &Bots,
        retry_at: &mut Instant,
    ) -> Vec<Arc<LoadedSession>> {
        let mut waiting = Vec::new();
        let direct = bot.requests(/*waiting*/ false);
        let belongs = |session: &Arc<LoadedSession>| {
            session
                .bot
                .as_ref()
                .is_some_and(|seat| seat.owner().root() == bot.root())
        };
        let is_chat = |session: &Arc<LoadedSession>| {
            belongs(session)
                && matches!(&session.bot, Some(seat @ BotSession::Chat(_)) if seat.is_current())
        };
        if (!direct.is_empty() || !bot.open_approvals().is_empty())
            && !self.loaded().values().any(is_chat)
        {
            // As if they were there: a question runs nothing, and they see
            // what is wrong with a hook beside it (see `bot_hooks`).
            let opened = self.bot_session(bot, BotPlace::Chat, Presence::PersonThere);
            if let Err(error) = opened.await {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_approvals", %error, "could not open the Rho chat, where the bot asks something");
            }
        }
        // As a rename left it: a question names the machine too.
        let here = machine_name();
        let loaded: Vec<_> = self.loaded().values().cloned().collect();
        for session in loaded.iter().filter(|session| belongs(session)) {
            let asks_here = is_chat(session);
            if asks_here {
                self.reload_chat_hooks(session).await;
            }
            let (gone, saved) = session.update_inputs(|inputs| {
                // Read under the requests' lock, as an answer settles.
                let asks = match asks_here {
                    true => bot.open_approvals(),
                    false => Vec::new(),
                };
                inputs.show_bot_approvals(asks, &here, *retry_at)
            });
            // Changes and available leads still wake dispatch and close old
            // approvals, but cannot hurry another failed attempt to open one.
            if saved.is_err() {
                *retry_at = Instant::now() + PAUSE;
            }
            // They go on in the chat that took its place.
            if asks_here {
                for (question, approval) in &direct {
                    let sent = self
                        .dispatch_request(session, question, approval, Decision::Direct)
                        .await;
                    if let Ok(Some(lead)) = sent {
                        waiting.push(lead);
                    }
                }
                for approval in gone {
                    let why = Ended::Closed(bot.why_withdrawn(&approval));
                    session.leave_line(
                        rho_bot::ended_line(&approval, &why, &here),
                        /*work*/ None,
                    );
                }
            }
        }
        waiting
    }

    /// Carries out the person's answer to request `id` in `session`, the
    /// private chat. The request stays open until that is done, and is as it
    /// was if it can't be done now. Only an answer that counted says so in the
    /// chat. Clients show an error as it comes, so each is a sentence for the
    /// person, and what went wrong inside is in the log.
    pub(super) async fn settle_bot_approval(
        &self,
        session: &Arc<LoadedSession>,
        id: InputRequestId,
        answered: Answered,
    ) -> Result<(), RpcError> {
        let decision = Decision::Owner {
            id,
            allowed: answered.allowed,
        };
        self.dispatch_request(session, &answered.question, &answered.approval, decision)
            .await
            .map(drop)
    }

    async fn dispatch_request(
        &self,
        session: &Arc<LoadedSession>,
        question: &rho_other_agents::question_id::QuestionId,
        approval: &rho_protocol::BotApproval,
        decision: Decision,
    ) -> Result<Option<Arc<LoadedSession>>, RpcError> {
        let (mut id, denied) = match decision {
            Decision::Owner { id, allowed } => (Some(id), !allowed),
            Decision::Direct => (None, false),
        };
        let seat = session
            .bot
            .as_ref()
            .filter(|seat| matches!(seat, BotSession::Chat(_)) && seat.is_current())
            .ok_or_else(|| not_counted(Refused::NoBot))?;
        let bot = seat.owner();
        let deciding = bot
            .claim_request(question, id.is_some(), Some(session.id.as_str().to_owned()))
            .map_err(not_counted)?;
        let mut waiting = None;
        let mut opened = None;
        let ended = match &deciding.target {
            _ if denied => Ended::Refused,
            rho_bot::Target::Lead { lead, .. } => {
                let result = match self.lead_recipient(lead).await {
                    Ok(recipient) => self.deliver_to_lead(&recipient, |has_reply| {
                        session.change_inputs(|inputs| {
                            let told = deciding.sending(has_reply).map_err(not_counted)?;
                            if let Some(input) = id.take() {
                                inputs.close_bot_approval(input, Resolution::Answered);
                            }
                            Ok(told)
                        })
                    }),
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => Ended::Allowed,
                    Err(error) if error.error_code() == Some(ErrorCode::SessionBusy) => {
                        let recipient = super::reopen::parse_session(lead)?;
                        waiting = self.loaded().get(&recipient).cloned();
                        if waiting.as_ref().is_some_and(|lead| !lead.feed.is_closed()) {
                            Ended::Allowed
                        } else {
                            waiting = None;
                            Ended::Closed(error.message)
                        }
                    }
                    Err(_) => {
                        Ended::Closed("unable to deliver; check the designated lead".to_owned())
                    }
                }
            }
            rho_bot::Target::Project(work) => match bot
                .may_start(deciding.channel, work, crate::app::bot_links::linked)
                .await
            {
                Err(why @ Refused::FolderAway(_)) if id.is_some() => return Err(not_counted(why)),
                Err(why) => Ended::Closed(why.to_string()),
                Ok(()) => match self.open_work(session, work).await {
                    Ok(worker) => {
                        opened = Some((work, worker));
                        Ended::Allowed
                    }
                    Err(NotOpened::FolderElse) => Ended::Closed(rho_bot::FOLDER_ELSE.to_owned()),
                    Err(NotOpened::Later(error) | NotOpened::Failed(error)) if id.is_some() => {
                        return Err(error)
                    }
                    Err(_) => Ended::Closed("could not open the project".to_owned()),
                },
            },
        };
        let resolution = match ended {
            Ended::Closed(_) => Resolution::Withdrawn,
            Ended::Allowed | Ended::Refused => Resolution::Answered,
        };
        let counted = session.change_inputs(|inputs| {
            let counted = if let Some((_, worker)) = &opened {
                self.bots
                    .start_work(worker.as_str(), || deciding.started(worker.as_str()))
            } else if waiting.is_some() {
                deciding.queued()
            } else {
                deciding.finish(ended.clone())
            }?;
            if let Some(id) = id.filter(|_| counted) {
                inputs.close_bot_approval(id, resolution);
            }
            Ok::<_, Refused>(counted)
        });
        if !matches!(counted, Ok(true)) {
            if let Some((work, worker)) = &opened {
                self.discard_work(work, worker).await;
            }
            return Err(not_counted(counted.err().unwrap_or(Refused::NotAsked)));
        }
        if matches!(decision, Decision::Owner { .. }) {
            let work = opened.map(|(work, worker)| work.done_in(worker.as_str()));
            session.leave_line(rho_bot::ended_line(approval, &ended, &machine_name()), work);
            if waiting.is_some() {
                // A refresh racing the answer could see Ready before it could claim it.
                drop(deciding);
                bot.tell_changed();
            }
        }
        Ok(waiting)
    }
}

/// Why an answer of the person did not count, for them to read.
fn not_counted(refused: Refused) -> RpcError {
    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_approvals", %refused, "an answer to a question of the bot did not count");
    let (code, why) = match refused {
        Refused::NotAsked | Refused::NotAdded | Refused::NotOnDiscord | Refused::NoBot => (
            ErrorCode::InputNotOpen,
            "This question is not open any more.",
        ),
        Refused::FolderAway(_) => (
            ErrorCode::SessionOpenFailed,
            "This folder can't be opened now. The log says why.",
        ),
        Refused::Deciding => (
            ErrorCode::InvalidParams,
            "Another answer to this is being carried out.",
        ),
        _ => (ErrorCode::InternalError, "Your answer could not be saved."),
    };
    RpcError::new(code, why)
}

impl LoadedSession {
    /// Has `line` stay in the conversation, for the person alone, with the way
    /// to the session of the `work` it tells of: after the turn under way,
    /// which its row must not cut in two.
    pub(super) fn leave_line(self: &Arc<Self>, line: String, work: Option<WorkSession>) {
        self.leave_line_over(line, /*below*/ None, work);
    }

    /// As [`Self::leave_line`], with the words `below` it as they are.
    pub(super) fn leave_line_over(
        self: &Arc<Self>,
        line: String,
        below: Option<String>,
        work: Option<WorkSession>,
    ) {
        let subject = match work {
            Some(WorkSession { session, machine }) => NotificationSubject::BotApproval {
                session: Some(session),
                machine,
            },
            None => NotificationSubject::BotApproval {
                session: None,
                machine: None,
            },
        };
        let session = Arc::clone(self);
        tokio::spawn(async move {
            let mut engine = session.engine.lock().await;
            let runtime = engine.as_mut().and_then(Engine::as_rho_mut);
            let Some(runtime) = runtime else {
                return;
            };
            let row = NotificationRow::single(
                NotificationCard {
                    title: line,
                    sender: "Rho".to_owned(),
                    recipient: "you".to_owned(),
                    delivery: NotificationDelivery::Received,
                    tone: NotificationTone::Neutral,
                    preview: NotificationPreview::Full,
                    visibility: NotificationVisibility::Conversation,
                    reference: None,
                    subtitle: None,
                    body: String::new(),
                    output: below,
                    details: Vec::new(),
                },
                subject,
                NotificationOutcome::Completed,
            );
            let row = DisplayRow::Notification(Box::new(row));
            if let Err(error) = runtime.save_row(row.clone()) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::bot_approvals", session = %session.id, %error, "could not save how a question of the bot ended");
            }
            session.feed.publish([card(&row)]);
        });
    }

    /// Whether the bot asks something in it, which nobody could answer once
    /// it is unloaded.
    pub(super) fn has_bot_approvals(&self) -> bool {
        self.inputs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .has_bot_approvals()
    }
}

#[cfg(test)]
#[path = "bot_approvals_tests.rs"]
mod tests;
