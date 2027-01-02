//! How a connection runs each call. The match names every call, so a new one
//! has to choose, as in [`crate::server_effect`], which says what a call may
//! change.

use crate::{
    methods::{
        SessionConfigureParams, SessionPromptParams, SessionPromptQuery, SessionRewindParams,
    },
    server_calls::ServiceCall,
    server_read::Schedule,
};

impl ServiceCall {
    /// How the connection runs the call: in the ordered lane, lined up on
    /// the session it takes in turn, or at once in a task of its own.
    pub(crate) fn schedule(&self) -> Schedule {
        match self {
            // Driving a browser for a person: each input after the last.
            Self::Browser(call) if call.drives() => Schedule::Lane,
            Self::Browser(_) => Schedule::OwnTask,
            // Keep child settings in request order without waiting for a turn.
            Self::InheritStartedSessions(_) => Schedule::Lane,
            Self::ConfigureSession(params) if params.change.for_started_sessions() => Schedule::Lane,
            // Behind the changes and turns read before it
            // ([`crate::SessionOrder`]).
            Self::PromptSession(SessionPromptQuery {
                params: SessionPromptParams { session, .. },
                ..
            })
            | Self::ConfigureSession(SessionConfigureParams { session, .. })
            | Self::RewindSession(SessionRewindParams { session, .. }) => {
                Schedule::InTurn(session.clone())
            }
            Self::Status
            | Self::Stop
            | Self::Restart
            | Self::Replace(_)
            | Self::NewSession(_)
            | Self::ForkSession(_)
            // Starts nothing: it reads what an earlier prompt started.
            | Self::PromptSent(_)
            | Self::CancelSession(_)
            // Joins the running turn, not the session's queue.
            | Self::SteerSession(_)
            | Self::UnsteerSession(_)
            | Self::AnswerSession(_)
            | Self::AnswerQuestion(_)
            | Self::AnswerQuestionByAgent(_)
            // Runs a whole action, which may wait on a session's turn.
            | Self::ControlAct(_)
            // Holds input timeouts; queues nothing on the runtime.
            | Self::HoldSession(_)
            | Self::SurfaceAction(_)
            | Self::SessionMcp(_)
            | Self::SessionMcpCatalog(_)
            | Self::SessionMcpResource(_)
            | Self::SessionMcpComplete(_)
            | Self::SessionMcpReload(_)
            | Self::SessionProcesses(_)
            | Self::ListSessionBackground
            | Self::SessionBackgroundStop(_)
            | Self::SessionBackgroundHold(_)
            | Self::SessionBackgroundEnded(_)
            | Self::ListSessionPullRequests(_)
            | Self::ShowSessionPullRequest(_)
            | Self::LinkSessionPullRequest(_)
            | Self::UnlinkSessionPullRequest(_)
            | Self::InspectSession(_)
            | Self::ReportSession(_)
            | Self::SessionTree(_)
            | Self::SessionHistory(_)
            | Self::SessionToolOutput(_)
            // Reads the tree between turns; changes nothing.
            | Self::PreviewSessionRewind(_)
            | Self::ReloadSessionHooks(_)
            // Answers mid-turn, so a prompt can wait on it.
            | Self::RefreshSessionCommands(_)
            | Self::ListSessions(_)
            | Self::ListSessionsDetailed(_)
            | Self::ListOwnedSessions(_)
            | Self::SearchSessions(_)
            | Self::SessionEvidence(_)
            | Self::RenameSession(_)
            | Self::MarkSession(_)
            | Self::PlaceSession(_)
            | Self::SeeSession(_)
            | Self::DeleteSession(_)
            | Self::PruneWorktrees(_)
            | Self::ListWorktrees(_)
            | Self::DeleteWorktrees(_)
            | Self::ListRuntimes(_)
            | Self::ReadLimits(..)
            | Self::ReadUsageHistory(_)
            | Self::ListProviders(_)
            | Self::MonitorGet(_)
            | Self::MonitorValidate(_)
            | Self::MonitorEnable(_)
            | Self::GetCliProxyApi(_)
            | Self::SetCliProxyApi(_)
            | Self::SaveAuthKey(_)
            | Self::LogoutAuth(_)
            | Self::ListAuths(_)
            | Self::ListMcpServers(_)
            | Self::GetMcpStatus(_)
            | Self::GetMcpConfig(_)
            | Self::SetMcpConfig(_)
            | Self::SetMcpSecret(_)
            | Self::GetMcpSecretStatus(_)
            | Self::DeleteMcpSecret(_)
            | Self::ProbeMcpServer(_)
            | Self::ListHooks(_)
            | Self::ReadHooksFile(_)
            | Self::WriteHooksFile(_)
            | Self::GetHooksConfig(_)
            | Self::SetHooksConfig(_)
            | Self::SetHooksTrust(_)
            | Self::ListAgents(_)
            | Self::SetAgentModel(_)
            | Self::ReadAgentFile(_)
            | Self::WriteAgentFile(_)
            | Self::DeleteAgentFile(_)
            | Self::ListExtensions(_)
            | Self::PrepareExtension(_)
            | Self::ApplyExtension(_)
            | Self::SetExtensionEnabled(_)
            | Self::SetExtensionSetting(_)
            | Self::ListPlugins(_)
            | Self::InstallPlugin(_)
            | Self::UpdatePlugins(_)
            | Self::SetPluginEnabled(_)
            | Self::RemovePlugin(_)
            | Self::CancelLogin(_)
            | Self::CompleteMcpLogin(_)
            | Self::ChooseStore(_)
            | Self::ConfigSchema
            | Self::RegisterConfig(_)
            | Self::SetConfig(_)
            | Self::GetConfigTable(_)
            | Self::SetConfigTable(_)
            | Self::RefreshModels(_)
            | Self::GlobalFiles(_)
            | Self::Skills(_)
            | Self::SharedStart(_)
            | Self::SharedStop(_)
            | Self::SharedSet(_)
            | Self::SharedOnlyHere(_)
            | Self::SharedFollow(_)
            | Self::Sync(_)
            | Self::Queue(_)
            | Self::Triggers(_)
            | Self::Bot(_)
            | Self::Mesh(_) => Schedule::OwnTask,
            Self::Host(call) if call.in_place() => Schedule::InPlace,
            Self::Host(_) => Schedule::OwnTask,
        }
    }
}

#[cfg(test)]
#[path = "server_schedule_tests.rs"]
mod tests;
