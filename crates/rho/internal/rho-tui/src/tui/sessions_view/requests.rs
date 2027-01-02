//! What the list asks of the daemon. Nothing waits: each request runs in a
//! task that ends in an [`Update`] when there is something to say.

use crate::tui::daemon_failure;
use std::{future::Future, path::Path, sync::Arc, time::Instant};

use rho_protocol::{
    methods::{SessionAnswer, SessionCancel, SessionDelete, SessionRename},
    DeleteWork, InputAnswer, SessionAnswerParams, SessionCancelParams, SessionDeleteParams,
    SessionId, SessionRenameParams,
};

use super::{keys::NewSession, leftovers::Leftover, reads::Update, SessionsView};
use crate::tui::{
    message_queue::RESTART_TO_STEER,
    session_requests::{message, new_session, open, prompt},
};
use rho_daemon_link::daemon_client::Daemon;

impl SessionsView {
    fn request<F>(&self, work: impl FnOnce(Arc<Daemon>) -> F)
    where
        F: Future<Output = Option<Update>> + Send + 'static,
    {
        let updates = self.updates.clone();
        let outlet = self.outlet.clone();
        let work = work(Arc::clone(&self.daemon));
        self.outlet.spawn(async move {
            if let Some(update) = work.await {
                outlet.deliver(update, &updates);
            }
        });
    }

    /// Answers the ask on screen, if it takes keys and was not answered.
    pub(super) fn answer(&mut self, answer: InputAnswer) {
        let now = Instant::now();
        let Some(ask) = self.answerable_ask(now) else {
            self.ignore_answer(now);
            return;
        };
        self.answered.insert(ask.clone());
        let (session, request) = ask.clone();
        let params = SessionAnswerParams {
            session,
            request,
            answer,
        };
        self.request(|daemon| async move {
            let refused = daemon_failure::ask::<SessionAnswer>(&daemon, &params)
                .await
                .err()?;
            Some(Update::NotAnswered {
                ask,
                why: format!("could not answer: {refused}"),
            })
        });
    }

    pub(super) fn stop(&self, session: SessionId) {
        self.request(|daemon| async move {
            let params = SessionCancelParams::new(session);
            let refused = daemon_failure::ask::<SessionCancel>(&daemon, &params)
                .await
                .err()?;
            Some(Update::Refused(format!("could not stop: {refused}")))
        });
    }

    pub(super) fn delete(&self, session: SessionId) {
        self.request(|daemon| async move {
            let params = SessionDeleteParams {
                session: session.clone(),
                unless_attached: true,
                work: DeleteWork::Refuse,
            };
            Some(
                match daemon_failure::ask::<SessionDelete>(&daemon, &params).await {
                    Ok(_) => Update::Deleted(session),
                    Err(refused) => Update::Refused(format!("could not delete: {refused}")),
                },
            )
        });
    }

    pub(super) fn rename(&self, session: SessionId, title: String) {
        self.request(|daemon| async move {
            let params = SessionRenameParams { session, title };
            Some(
                match daemon_failure::ask::<SessionRename>(&daemon, &params).await {
                    Ok(_) => Update::Changed,
                    Err(refused) => Update::Refused(format!("could not rename: {refused}")),
                },
            )
        });
    }

    pub(super) fn send_message(&self, session: SessionId, text: String) {
        let under_way = self
            .nodes
            .iter()
            .any(|node| node.session.as_ref() == Some(&session) && node.in_progress);
        let typed = Leftover::message(session.clone(), text.clone());
        let typed = self.outlet.under_way(typed);
        self.request(|daemon| async move {
            let sent = message(daemon, session.clone(), text.clone()).await;
            typed.answered();
            match sent {
                Ok(false) if under_way => Some(Update::Refused(RESTART_TO_STEER.to_owned())),
                Ok(_) => None,
                Err(error) => Some(Update::NotSent {
                    session,
                    text,
                    why: format!("could not send the message: {error}"),
                }),
            }
        });
    }

    pub(super) fn start(&self, new: NewSession) {
        let params = new_session(
            &self.launch,
            Path::new(new.folder.value.trim()),
            new.worktree,
        );
        let mut typed = self.outlet.under_way(Leftover::start(new.clone()));
        self.request(|daemon| async move {
            let session = match open(&daemon, &params).await {
                Ok(session) => session,
                Err(refused) => {
                    typed.answered();
                    return Some(Update::NotStarted {
                        new,
                        why: format!("could not start the session: {refused:#}"),
                    });
                }
            };
            let text = new.prompt.value;
            typed.becomes(Leftover::message(session.clone(), text.clone()));
            let sent = prompt(daemon, session.clone(), text.clone()).await;
            typed.answered();
            Some(match sent {
                Ok(()) => Update::Changed,
                // The session is there, so its own message key tries again,
                // not the one that would start another.
                Err(refused) => Update::NotSent {
                    session,
                    text,
                    why: format!("could not send the prompt: {refused}"),
                },
            })
        });
    }
}
