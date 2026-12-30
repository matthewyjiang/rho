//! The session a tool set serves. A fork can change the id but not replace
//! the inbox the host attached when it opened the session.

use std::sync::{Arc, OnceLock, RwLock};

use crate::app::peer_sessions::PeerInbox;

/// The host constructs each live tool at its slot in the inventory. The
/// constructor is shared with children, never the binding or the tool.
#[derive(Clone, Copy, Debug)]
pub struct SessionHost {
    pub tools: fn(LiveTool<'_>) -> super::StaticToolBundle,
    pub ledger: crate::usage::Ledger,
}

pub enum LiveTool<'a> {
    ChannelReads {
        channel: &'a rho_bot::ChannelSession,
        max_output_bytes: usize,
        seen_files: rho_tools::SeenFiles,
    },
    ChannelMessages(rho_bot::ChannelSession),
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
pub struct SessionBinding {
    id: Arc<RwLock<Option<String>>>,
    /// Where the daemon tells the session of the turns its `new` and
    /// `prompt` start, when it is told (see `app::peer_sessions`).
    peers: Arc<OnceLock<PeerInbox>>,
}

impl SessionBinding {
    pub fn bind(&self, id: &str) {
        *self.id.write().expect("session search binding poisoned") = Some(id.to_owned());
    }

    pub(super) fn bind_peers(&self, inbox: PeerInbox) {
        // A session's tools are bound to one inbox, once.
        let _ = self.peers.set(inbox);
    }

    pub fn current(&self) -> Option<String> {
        self.id
            .read()
            .expect("session search binding poisoned")
            .clone()
    }

    pub fn peers(&self) -> Option<&PeerInbox> {
        self.peers.get()
    }
}

impl super::AppToolSet {
    pub fn bind_session_search(&self, id: &str) {
        self.session_search.bind(id);
    }

    /// Gives the `sessions` tool the inbox where the daemon tells this
    /// session of the turns it starts (see `app::peer_sessions`).
    pub fn bind_peer_sessions(&self, inbox: PeerInbox) {
        self.session_search.bind_peers(inbox);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn named_tool(name: &str) -> Arc<dyn rho_sdk::tool::Tool> {
    Arc::new(rho_sdk::tool::ScriptedTool::new(
        rho_sdk::model::ToolSpec {
            name: name.into(),
            description: String::new(),
            input_schema: serde_json::json!({"type": "object"}),
        },
        rho_sdk::tool::ScriptedToolOutcome::Success(rho_sdk::tool::ToolOutput::text("ok")),
    ))
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_host() -> SessionHost {
    use super::StaticToolBundle;
    SessionHost {
        ledger: crate::usage::Ledger::Disabled,
        tools: |tool| match tool {
            LiveTool::Sessions { .. } | LiveTool::Channel { .. } => {
                StaticToolBundle::new(vec![named_tool("sessions")])
            }
            LiveTool::Trigger { .. } => StaticToolBundle::new(vec![named_tool("trigger")]),
            LiveTool::ChannelMessages(_) => StaticToolBundle::alone(
                ["message_channel", "react", "start_work"]
                    .map(named_tool)
                    .into(),
            ),
            LiveTool::ChannelReads { .. } => StaticToolBundle::new(
                ["read_file", "grep", "glob", "write_file", "edit"]
                    .map(named_tool)
                    .into(),
            ),
        },
    }
}
