use rho_sdk::{
    CapabilityOperation, CapabilityRequest, CapabilitySource, PolicyDecision, WorkspacePolicy,
};
use rho_tools::FileLimit as _;

use crate::app::bot::ChannelSession;
use crate::permission_policy::{ModePolicy, SessionWriteLog};
use crate::tools::channel_shell;
use rho_other_agents::permission::PermissionMode;

#[derive(Clone)]
pub(crate) enum AppPolicy {
    Allow,
    Mode(ModePolicy),
    /// A bot channel's session, in whatever mode: it reads what its channel
    /// may, its own conversation and its bot's Rho chat, writes the bot's
    /// `MEMORY.md` and `log.md`, uses the web and runs commands in their sandbox if its
    /// owner lets it, and asks nobody for more.
    Channel(ChannelSession),
}

impl AppPolicy {
    /// The policy of `mode` for a session whose commands find executables
    /// on `search_path` (see [`ModePolicy::for_mode`]), or of a
    /// bot channel's, if it is one.
    pub(crate) fn for_mode(
        mode: PermissionMode,
        writes: SessionWriteLog,
        search_path: Option<std::ffi::OsString>,
        channel: Option<&ChannelSession>,
    ) -> Self {
        if let Some(channel) = channel {
            return Self::Channel(channel.clone());
        }
        match ModePolicy::for_mode(mode, writes, search_path) {
            Some(policy) => Self::Mode(policy),
            None => Self::Allow,
        }
    }
}

impl WorkspacePolicy for AppPolicy {
    fn evaluate(&self, request: &CapabilityRequest) -> PolicyDecision {
        match self {
            Self::Allow => PolicyDecision::Allow,
            Self::Mode(policy) => policy.evaluate(request),
            Self::Channel(session) => {
                let allowed = match request.operation() {
                    // The `sessions` tool of such a session reads only its own
                    // conversation and its bot's Rho chat, which are kept with
                    // all others.
                    CapabilityOperation::ReadPath { .. }
                        if *request.source() == CapabilitySource::built_in_tool("sessions") =>
                    {
                        true
                    }
                    CapabilityOperation::ReadPath { path, .. } => session.allows(path),
                    CapabilityOperation::WritePath { path, .. } => session.allows_write(path),
                    CapabilityOperation::NetworkAccess(_) => session.may_browse(),
                    CapabilityOperation::ExecuteProcess(_)
                        if *request.source() == channel_shell::source() =>
                    {
                        session.may_run_commands()
                    }
                    _ => false,
                };
                match allowed {
                    true => PolicyDecision::Allow,
                    false => PolicyDecision::Deny {
                        reason: "This session can only read what its channel may, write the bot's MEMORY.md and log.md, and use the web or run commands where its owner allows that.".to_owned(),
                    },
                }
            }
        }
    }
}
