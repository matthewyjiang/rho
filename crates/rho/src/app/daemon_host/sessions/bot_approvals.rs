//! Shows the person what waits for their yes (see `app::bot`): each question
//! is open, as a request of its own, in the private chat, wherever it came
//! up, for as long as the bot's record has it. So the chat is opened for one,
//! also after a restart.

use std::{sync::Arc, time::Duration};

use rho_protocol::{
    display::{
        NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
        NotificationSubject, NotificationTone, NotificationVisibility,
    },
    ErrorCode, InputRequestId, Resolution, RpcError,
};

use super::{bot_work::NotOpened, engine::Engine, inputs::Answered, LoadedSession, Sessions};
use crate::{
    app::{
        bot::{self, BotSession, Bots, Ended, Refused, WorkSession},
        daemon_http::device_pair::machine_name,
        session_events::card,
    },
    display_transcript::{DisplayRow, NotificationRow},
    hooks::Presence,
    paths::BotPlace,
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
        loop {
            // Before the look, so no change after it is missed.
            let changed = bot.changed();
            tokio::pin!(changed);
            self.show_bot_approvals_now(bot).await;
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed => {}
                () = tokio::time::sleep(PAUSE), if !bot.open_approvals().is_empty() => {}
            }
        }
    }

    pub(super) async fn show_bot_approvals_now(&self, bot: &Bots) {
        let direct = bot.requests(/*required*/ false);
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
                tracing::warn!(%error, "could not open the private chat, where the bot asks something");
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
            let gone = session.change_inputs(|inputs| {
                // Read under the requests' lock, as an answer settles.
                let asks = match asks_here {
                    true => bot.open_approvals(),
                    false => Vec::new(),
                };
                inputs.show_bot_approvals(asks, &here)
            });
            // They go on in the chat that took its place.
            if asks_here {
                for (question, approval) in &direct {
                    let sent = self
                        .dispatch_request(session, question, approval, Decision::Direct)
                        .await;
                    if sent.is_err() {
                        bot.cancel_direct(question);
                    }
                }
                for approval in gone {
                    let why = Ended::Closed(bot.why_withdrawn(&approval));
                    session.leave_line(bot::ended_line(&approval, &why, &here), /*work*/ None);
                }
            }
        }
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
    }

    async fn dispatch_request(
        &self,
        session: &Arc<LoadedSession>,
        question: &crate::app::self_questions::QuestionId,
        approval: &rho_protocol::BotApproval,
        decision: Decision,
    ) -> Result<(), RpcError> {
        let (id, denied) = match decision {
            Decision::Owner { id, allowed } => (Some(id), !allowed),
            Decision::Direct => (None, false),
        };
        let seat = session
            .bot
            .as_ref()
            .filter(|seat| matches!(seat, BotSession::Chat(_)) && seat.is_current())
            .ok_or_else(|| not_counted(Refused::NoBot))?;
        let bot = seat.owner();
        if let rho_protocol::BotAction::Handoff { lead, .. } = &approval.action {
            // Reopening can block. Leave the question revocable until every
            // asynchronous preparation has finished, including the message check.
            let prepared = if !denied {
                match self.lead_recipient(lead).await {
                    Ok(recipient) => bot
                        .verify_handoff(approval)
                        .await
                        .map(|()| recipient)
                        .map_err(|_| {
                            Ended::Closed(
                                "the original Discord message changed or is unavailable".to_owned(),
                            )
                        }),
                    Err(error) => Err(lead_failure(&error)),
                }
            } else {
                Err(Ended::Refused)
            };
            let (channel, ask, text) = session
                .change_inputs(|inputs| {
                    let taken =
                        bot.consume_handoff(&session.id, question, approval, id.is_some())?;
                    if let Some(id) = id {
                        inputs.close_bot_approval(id, Resolution::Answered);
                    }
                    Ok::<_, Refused>(taken)
                })
                .map_err(not_counted)?;
            let ended = match prepared {
                Err(ended) => ended,
                Ok(recipient) => match self.deliver_to_lead(&recipient, text) {
                    Ok(()) => Ended::Allowed,
                    Err(error) => lead_failure(&error),
                },
            };
            bot.handoff_outcome(channel, ask, ended == Ended::Allowed);
            if id.is_some() {
                let line = bot::ended_line(approval, &ended, &machine_name());
                session.leave_line(line, /*work*/ None);
            }
            return Ok(());
        }
        let deciding = if id.is_some() {
            bot.decide(question)
        } else {
            bot.claim_work(question, /*required*/ false)
        }
        .map_err(not_counted)?;
        let work = &deciding.work;
        // Its asker had the level a moment ago, or it would be withdrawn.
        let (ended, work) = match denied {
            true => (Ended::Refused, None),
            false => match bot.may_start(deciding.channel, work).await {
                Err(why @ Refused::FolderAway(_)) => return Err(not_counted(why)),
                // Another try can't help.
                Err(why) => (Ended::Closed(why.to_string()), None),
                Ok(()) => match self.open_work(session, work).await {
                    Ok(opened) => (Ended::Allowed, Some(opened)),
                    Err(NotOpened::FolderElse) => {
                        (Ended::Closed(bot::FOLDER_ELSE.to_owned()), None)
                    }
                    Err(NotOpened::Later(error) | NotOpened::Failed(error)) => return Err(error),
                },
            },
        };
        let (ended, work) = if let (Some(opened), Some(source)) = (&work, &deciding.work.source) {
            if source.verify(bot, deciding.channel).await.is_err() {
                self.discard_work(&deciding.work, opened).await;
                (
                    Ended::Closed("the original message changed or is unavailable".to_owned()),
                    None,
                )
            } else {
                (ended, work)
            }
        } else {
            (ended, work)
        };
        let resolution = match ended {
            Ended::Closed(_) => Resolution::Withdrawn,
            Ended::Allowed | Ended::Refused => Resolution::Answered,
        };
        let waited = session.change_inputs(|inputs| {
            let waited = match &work {
                Some(work) => self
                    .bots
                    .start_work(work.as_str(), || deciding.started(work.as_str())),
                None => deciding.refused(),
            }?;
            if let Some(id) = id.filter(|_| waited) {
                inputs.close_bot_approval(id, resolution);
            }
            Ok::<_, Refused>(waited)
        });
        if !matches!(waited, Ok(true)) {
            if let Some(opened) = &work {
                self.discard_work(&deciding.work, opened).await;
            }
        }
        if !waited.map_err(not_counted)? {
            return Err(not_counted(Refused::NotAsked));
        }
        if id.is_none() {
            return Ok(());
        }
        let work = work.map(|opened| deciding.work.done_in(opened.as_str()));
        let line = bot::ended_line(approval, &ended, &machine_name());
        session.leave_line(line, work);
        Ok(())
    }
}

fn lead_failure(error: &RpcError) -> Ended {
    if error.error_code() == Some(ErrorCode::SessionBusy) {
        Ended::Closed("the lead is busy; ask again when idle".to_owned())
    } else {
        Ended::Closed("unable to deliver; check the designated lead".to_owned())
    }
}

/// Why an answer of the person did not count, for them to read.
fn not_counted(refused: Refused) -> RpcError {
    tracing::warn!(%refused, "an answer to a question of the bot did not count");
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
                tracing::warn!(session = %session.id, %error, "could not save how a question of the bot ended");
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
