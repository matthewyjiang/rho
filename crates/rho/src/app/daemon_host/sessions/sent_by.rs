//! Who wrote a message another session sent through session control
//! ([`rho_protocol::SessionPromptQuery::from`],
//! [`rho_protocol::SessionSteerQuery::from`]).

use rho_protocol::MessageOrigin;

use super::{limit::SessionLimit, reopen::parse_session, Sessions};
use crate::app::mesh::addressed::Addressed;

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
