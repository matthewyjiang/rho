//! Where a question a session holds goes once that session's turn ends
//! without answering it.
//!
//! A question a started session asks is held first by the session that
//! started it, when that session may answer it (see `peer_wake`): the
//! request names it as `held_by`, and it may answer
//! (`answer_question`). As a turn of the holder ends with the question
//! still open, the question moves on, one level at a time:
//!
//! - **Up**, when the holder reports to the session that started it (see
//!   `app::starter_report`), that starter is loaded to hear, and it may act
//!   on sessions: it holds the question now, and is told of it, with the
//!   holder's last answer as its note. Nothing below the top waits on a
//!   person, so a question its brief does not settle reaches the session
//!   that may decide.
//! - **To the person**, otherwise: the question is theirs, as one never
//!   told is.
//!
//! A question whose notice still waits in the holder's inbox, which no turn
//! of the holder took, stays with the holder: the turn that takes it moves
//! it on as it ends. A holder that is gone gives each question it holds to
//! the person (see
//! `PeerWake`'s drop). Each move tells the asking session's clients
//! ([`rho_protocol::SessionEvent::InputHolderChanged`]). A person may
//! answer a held question first, from the asking session.

use std::sync::Arc;

use rho_protocol as wire;

use super::LoadedSession;

impl LoadedSession {
    /// Moves on each open question this session holds, its turn having
    /// ended with `note` as its last answer: up to `starter`, the session
    /// that started this one while it is loaded, when this session reports
    /// to it, else to the person. Call as the turn ends.
    pub(super) fn pass_on_held(&self, note: Option<String>, starter: Option<Arc<LoadedSession>>) {
        let told = self.peer_wake.take_told();
        if told.is_empty() {
            return;
        }
        let up = starter.filter(|starter| {
            self.peer_wake.reports_to() == Some(&starter.id)
                && starter.peer_wake.inbox().is_some()
                && self.jobs.may_act_on_sessions(&starter.id).is_ok()
        });
        let passer = wire::SessionId::new(self.id.as_str());
        for (asking, holder) in told {
            let questions = asking.feed.held_questions(&holder);
            if questions.is_empty() {
                continue;
            }
            // No turn of this session saw it yet.
            if self
                .peer_wake
                .inbox()
                .is_some_and(|inbox| inbox.holds_notice_of(asking.id.as_str()))
            {
                self.peer_wake.hold_for(&self.id, &asking);
                continue;
            }
            let ids: Vec<_> = questions.iter().map(|(id, _)| *id).collect();
            let Some((starter, inbox)) = up
                .as_ref()
                .and_then(|starter| Some((starter, starter.peer_wake.inbox()?)))
            else {
                asking.feed.move_questions(&ids, /*held_by*/ None);
                continue;
            };
            asking
                .feed
                .move_questions(&ids, Some(&wire::SessionId::new(starter.id.as_str())));
            starter.peer_wake.hold_for(&starter.id, &asking);
            for (request, ask) in questions {
                inbox.tell_passed_up(
                    asking.id.as_str(),
                    asking.feed.name(),
                    request,
                    ask,
                    crate::app::peer_sessions::PassedUp {
                        by: passer.to_string(),
                        note: note.clone().unwrap_or_default(),
                    },
                );
            }
        }
    }
}
