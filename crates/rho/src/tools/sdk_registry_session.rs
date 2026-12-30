//! The session a tool set serves. A fork can change the id but not replace
//! the inbox the host attached when it opened the session.

use std::sync::{Arc, OnceLock, RwLock};

use crate::app::peer_sessions::PeerInbox;

#[derive(Clone, Default)]
pub(in crate::tools) struct SessionBinding {
    id: Arc<RwLock<Option<String>>>,
    /// Where the daemon tells the session of the turns its `new` and
    /// `prompt` start, when it is told (see `app::peer_sessions`).
    peers: Arc<OnceLock<PeerInbox>>,
}

impl SessionBinding {
    pub(in crate::tools) fn bind(&self, id: &str) {
        *self.id.write().expect("session search binding poisoned") = Some(id.to_owned());
    }

    pub(super) fn bind_peers(&self, inbox: PeerInbox) {
        // A session's tools are bound to one inbox, once.
        let _ = self.peers.set(inbox);
    }

    pub(in crate::tools) fn current(&self) -> Option<String> {
        self.id
            .read()
            .expect("session search binding poisoned")
            .clone()
    }

    pub(in crate::tools) fn peers(&self) -> Option<&PeerInbox> {
        self.peers.get()
    }
}
