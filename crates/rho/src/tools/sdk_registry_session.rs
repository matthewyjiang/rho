//! The session a tool set serves. A fork can change the id but not replace
//! the inbox the host attached when it opened the session.

use std::sync::{Arc, OnceLock, RwLock};

use crate::app::peer_sessions::PeerInbox;

/// The host constructs each live tool at its slot in the inventory. The
/// constructor is shared with children, never the binding or the tool.
pub(crate) type LiveTools = fn(LiveTool<'_>) -> super::StaticToolBundle;

pub(crate) enum LiveTool<'a> {
    Sessions {
        binding: SessionBinding,
        recall: Option<crate::session::recall::RecallStore>,
        environment: &'a crate::session_environment::SessionEnvironment,
        config: &'a crate::config::Config,
    },
    Channel {
        binding: SessionBinding,
        channel: &'a rho_bot::ChannelSession,
        recall: crate::session::recall::RecallStore,
        max_output_bytes: usize,
    },
    Trigger {
        inbox: &'a crate::app::triggers::TriggerInbox,
        capabilities: &'a crate::agent::AgentCapabilities,
        environment: &'a crate::session_environment::SessionEnvironment,
        config: &'a crate::config::Config,
    },
}

#[derive(Clone, Default)]
pub(crate) struct SessionBinding {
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

impl super::AppToolSet {
    pub(crate) fn bind_session_search(&self, id: &str) {
        self.session_search.bind(id);
    }

    /// Gives the `sessions` tool the inbox where the daemon tells this
    /// session of the turns it starts (see `app::peer_sessions`).
    pub(crate) fn bind_peer_sessions(&self, inbox: PeerInbox) {
        self.session_search.bind_peers(inbox);
    }
}
