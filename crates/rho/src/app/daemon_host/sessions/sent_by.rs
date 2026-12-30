//! Who wrote a message another session sent through session control
//! ([`rho_protocol::SessionPromptQuery::from`],
//! [`rho_protocol::SessionSteerQuery::from`]).

use std::sync::Arc;

use rho_protocol::MessageOrigin;

use super::{limit::SessionLimit, reopen::parse_session, LoadedSession, Sessions};
use rho_sessions::app::{session_address::Addressed, triggers::By};

/// Who speaks to a session with a message, as its triggers count it: the
/// agent of this daemon's session `from`, or else a person if one sent it.
/// `None` for another agent, whose message neither ends nor brings what a
/// trigger's run began.
pub(super) fn speaker(from: Option<&rho_protocol::SessionId>, by_person: bool) -> Option<By<'_>> {
    match from {
        Some(from) => Some(By::Agent(from)),
        None => by_person.then_some(By::Person),
    }
}

impl Sessions {
    /// The session that sends a message: a linked machine's, which its
    /// limit checked, when one sends it, else this daemon's session `from`
    /// a client named, taken as said but only when it is a session id, as
    /// the model reads it in a stamp line, which other text must not pass
    /// for.
    pub(super) fn prompter(
        &self,
        limit: Option<&SessionLimit>,
        from: Option<rho_protocol::SessionId>,
    ) -> Option<Addressed> {
        match limit {
            Some(limit) => limit.sender.clone(),
            None => parse_session(&from?).ok().map(Addressed::Here),
        }
    }

    /// The loaded session whose turn `prompter` runs in: itself, or the one
    /// that owns it, for a subagent or a workflow node.
    pub(super) fn loaded_above(&self, prompter: &Addressed) -> Option<Arc<LoadedSession>> {
        let job = self.job_writing(prompter.local()?)?;
        let above = self.jobs.runs_under(&job)?;
        self.loaded().get(&above.session).cloned()
    }

    /// Who wrote a message `prompter` sent: this daemon's session, with its
    /// title as it is now, kept with the message from then on, or no title
    /// when the daemon has not loaded it; or a session of the machine whose
    /// limit `limit` is.
    pub(super) fn written_by(
        &self,
        prompter: &Addressed,
        limit: Option<&SessionLimit>,
    ) -> Option<MessageOrigin> {
        match (prompter, limit) {
            (Addressed::Here(id), None) => {
                let loaded = self.loaded().get(id).cloned();
                let title = loaded.and_then(|session| session.feed.title());
                Some(MessageOrigin::session(
                    rho_protocol::SessionId::new(id.to_string()),
                    title,
                ))
            }
            (Addressed::There(address), Some(limit)) => Some(MessageOrigin::remote_session(
                address.clone(),
                &limit.machine,
            )),
            // A linked machine names its own sessions alone, and a client
            // this daemon's.
            (Addressed::Here(_), Some(_)) | (Addressed::There(_), None) => None,
        }
    }
}
