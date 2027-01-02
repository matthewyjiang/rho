//! Which calls answer from this machine's own files and memory, so that a
//! connection counts them toward the requests it takes at once
//! ([`crate::server_backlog::UNANSWERED_REQUESTS`]), and which stay open by
//! design. Each match names every call, so a new one has to choose, as in
//! [`crate::server_effect`], which says what a call may change.
//!
//! Uploads and transcript exports are in neither: each connection already
//! runs at most one or two at a time.

use crate::{
    server_bot::BotCall,
    server_calls::ServiceCall,
    server_host::HostCall,
    server_host_forge::ForgeCall,
    server_host_git::GitCall,
    server_queue::QueueCall,
    server_settings::WatchRequest,
    server_streams::{AttachRequest, StreamRequest},
    server_triggers::TriggerCall,
};

/// When a call answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answers {
    /// As soon as this machine's files and memory tell it, or git on them.
    /// One that hangs, as on a dead disk, is not meant to.
    Promptly,
    /// Once something else happens: a person, a turn, a program, another
    /// machine, or a call the client sent before. Counting it could lock the
    /// connection, as the client may have to send another request, such as a
    /// cancel or an answer, to end it. When in doubt, a call is this.
    Eventually,
}

impl ServiceCall {
    pub(crate) fn answers(&self) -> Answers {
        match self {
            // Session waits among them.
            Self::ControlAct(_) => Answers::Eventually,
            // They take the session in turn, behind a handoff or a turn's
            // start.
            Self::PromptSession(_)
            | Self::PromptSent(_)
            | Self::ConfigureSession(_)
            | Self::RewindSession(_) => Answers::Eventually,
            // They wait for what holds the session's engine, such as a model
            // change that writes a summary.
            Self::InspectSession(_)
            | Self::ReportSession(_)
            | Self::PreviewSessionRewind(_)
            | Self::ReloadSessionHooks(_) => Answers::Eventually,
            // They run the ordered lane, behind the calls before them, a
            // browser's among them.
            Self::InheritStartedSessions(_) | Self::Browser(_) => Answers::Eventually,
            // They start an agent's program or MCP servers, or ask one.
            Self::NewSession(_)
            | Self::ForkSession(_)
            | Self::SessionMcpResource(_)
            | Self::SessionMcpComplete(_)
            | Self::SessionMcpReload(_)
            | Self::ProbeMcpServer(_)
            | Self::ListRuntimes(_)
            | Self::SurfaceAction(_) => Answers::Eventually,
            // A turn or its tool may have to take these first.
            Self::CancelSession(_)
            | Self::SteerSession(_)
            | Self::UnsteerSession(_)
            | Self::AnswerSession(_)
            | Self::AnswerQuestion(_)
            | Self::AnswerQuestionByAgent(_)
            | Self::HoldSession(_)
            | Self::SessionBackgroundStop(_)
            | Self::DeleteSession(_) => Answers::Eventually,
            // They ask a forge, a provider or a plugin's source, over the
            // network, or wait for one that does.
            Self::ListSessionPullRequests(_)
            | Self::ShowSessionPullRequest(_)
            | Self::LinkSessionPullRequest(_)
            | Self::UnlinkSessionPullRequest(_)
            | Self::ReadLimits(..)
            | Self::MonitorGet(_)
            | Self::MonitorValidate(_)
            | Self::MonitorEnable(_)
            | Self::RefreshModels(_)
            | Self::SetCliProxyApi(_)
            | Self::InstallPlugin(_)
            | Self::SetPluginEnabled(_)
            | Self::RemovePlugin(_)
            | Self::UpdatePlugins(_) => Answers::Eventually,
            // Sign-ins, and the credential store, which may ask the person to
            // unlock it. Setting the MCP config waits for it in a sync.
            Self::CancelLogin(_)
            | Self::CompleteMcpLogin(_)
            | Self::SaveAuthKey(_)
            | Self::LogoutAuth(_)
            | Self::ListProviders(_)
            | Self::ListAuths(_)
            | Self::GetCliProxyApi(_)
            | Self::GetMcpStatus(_)
            | Self::ChooseStore(_)
            | Self::SetMcpConfig(_)
            | Self::SetMcpSecret(_)
            | Self::GetMcpSecretStatus(_)
            | Self::DeleteMcpSecret(_)
            | Self::Sync(_) => Answers::Eventually,
            // They ask other machines.
            Self::Mesh(_)
            | Self::SharedStart(_)
            | Self::SharedStop(_)
            | Self::SharedSet(_)
            | Self::SharedOnlyHere(_)
            | Self::SharedFollow(_) => Answers::Eventually,
            // A linked machine asks it, on the one connection that carries its
            // cancels and pings too, and it runs on once given up as late.
            Self::SessionEvidence(_) => Answers::Eventually,
            // They wait for what the daemon runs to end.
            Self::Stop | Self::Restart | Self::Replace(_) => Answers::Eventually,
            Self::Host(call) => call.answers(),
            Self::Triggers(call) => call.answers(),
            Self::Bot(call) => call.answers(),
            Self::Queue(call) => call.answers(),
            // Opening a session that is not loaded can hold up the reads among
            // these, credential store included, and ends by itself; they count
            // as their answers are the largest.
            Self::SessionHistory(_) | Self::SessionToolOutput(_) => Answers::Promptly,
            // It checks the credential store, which ends without another
            // request from the client, and each check holds a thread. So it
            // counts, though the store may be slow.
            Self::Status => Answers::Promptly,
            // Those on `config.toml` can wait behind a sync that reads the
            // credential store while it holds the file. That too ends without
            // another request.
            Self::SessionMcp(_)
            | Self::SessionMcpCatalog(_)
            | Self::SessionProcesses(_)
            | Self::ListSessionBackground
            | Self::SessionBackgroundHold(_)
            | Self::SessionBackgroundEnded(_)
            | Self::SessionTree(_)
            | Self::RefreshSessionCommands(_)
            | Self::ListSessions(_)
            | Self::ListSessionsDetailed(_)
            | Self::ListOwnedSessions(_)
            | Self::SearchSessions(_)
            | Self::RenameSession(_)
            | Self::MarkSession(_)
            | Self::PlaceSession(_)
            | Self::SeeSession(_)
            | Self::PruneWorktrees(_)
            | Self::ListWorktrees(_)
            | Self::DeleteWorktrees(_)
            | Self::ReadUsageHistory(_)
            | Self::ListMcpServers(_)
            | Self::GetMcpConfig(_)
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
            | Self::ConfigSchema
            | Self::RegisterConfig(_)
            | Self::SetConfig(_)
            | Self::GetConfigTable(_)
            | Self::SetConfigTable(_)
            | Self::GlobalFiles(_)
            | Self::Skills(_) => Answers::Promptly,
        }
    }
}

impl QueueCall {
    fn answers(&self) -> Answers {
        match self {
            // The queue's own file and memory, whatever the session's turn does.
            Self::Read(_) | Self::Remove(_) | Self::SendNow(_) => Answers::Promptly,
        }
    }
}

impl TriggerCall {
    fn answers(&self) -> Answers {
        match self {
            // They run a check the user wrote, or start a turn.
            Self::Save(_) | Self::Run(_) => Answers::Eventually,
            Self::Remove(_) | Self::Pause(_) => Answers::Promptly,
        }
    }
}

impl BotCall {
    fn answers(&self) -> Answers {
        match self {
            // They ask Discord, or use the credential store, or will: setting
            // the bot's face answers whether Discord took it.
            Self::Set(_)
            | Self::DiscordAdd(_)
            | Self::DiscordRemove(_)
            | Self::Remove(_)
            | Self::Channels(_)
            | Self::ChannelAdd(_)
            | Self::ChannelWriters(_)
            | Self::ChannelLevel(_) => Answers::Eventually,
            // They can open a chat, a channel session or an existing lead.
            Self::Open(_) | Self::ChannelOpen(_) | Self::ChannelLead(_) => Answers::Eventually,
            // It tries the sandbox.
            Self::ChannelShellAccess(_) => Answers::Eventually,
            // It ends the channel's turn and deletes its sessions.
            Self::ChannelRemove(_) => Answers::Eventually,
            // A linked machine asks them, as it does `SessionEvidence`.
            Self::LinkedFolder(_) | Self::LinkedRead(_) => Answers::Eventually,
            Self::Add(_)
            | Self::Removal(_)
            | Self::ChannelCanRead(_)
            | Self::ChannelWorkApproval(_)
            | Self::ChannelPostApproval(_)
            | Self::ChannelDefaultMode(_)
            | Self::ChannelWebAccess(_) => Answers::Promptly,
        }
    }
}

impl HostCall {
    fn answers(&self) -> Answers {
        match self {
            // Until the stream has bytes, which its shell or program may
            // write only once the client types.
            Self::Read(_) => Answers::Eventually,
            // They run a program, some with a person's sign-in, or download.
            Self::Info(_)
            | Self::Update(_)
            | Self::UpdateResult(_)
            | Self::UpdateCheck(_)
            | Self::InstallRuntime(_)
            | Self::RuntimeSignInStatus(_)
            | Self::RuntimeLogout(_)
            | Self::RuntimeLoginCode(_)
            | Self::Shell(_)
            | Self::GuestInstall(_)
            | Self::GuestCreate(_)
            | Self::GuestRevoke(_) => Answers::Eventually,
            // Some ask other machines.
            Self::Device(_) => Answers::Eventually,
            // Closing ends what the stream carries.
            Self::Close(_) => Answers::Eventually,
            // Behind a guest being made, which reads the credential store.
            Self::GuestStatus(_) => Answers::Eventually,
            Self::Fs(_) => Answers::Promptly,
            Self::Git(call) => match call {
                GitCall::Clone(_) => Answers::Eventually,
                GitCall::Repos(_) | GitCall::Diff(_) => Answers::Promptly,
            },
            Self::Forge(call) => match call {
                ForgeCall::List(_)
                | ForgeCall::Status(_)
                | ForgeCall::Diff(_)
                | ForgeCall::Artifacts(_)
                | ForgeCall::Show(_)
                | ForgeCall::ActByHost(_)
                | ForgeCall::Act(_)
                | ForgeCall::Fetch(_) => Answers::Eventually,
            },
        }
    }
}

impl StreamRequest {
    pub(crate) fn answers(&self) -> Answers {
        match self {
            Self::ProviderSetup(_)
            | Self::Login(_)
            | Self::McpLogin(_)
            | Self::RuntimeLogin(..) => Answers::Eventually,
            // It may start the browser.
            Self::BrowserWatch(_) => Answers::Eventually,
            // It may open the session, which starts what runs it, and waits
            // for a turn that is starting.
            Self::Attach(AttachRequest::Attach(_), _) => Answers::Eventually,
            // They read the credential store, as listing the sign-ins does.
            Self::Watch(WatchRequest::Models(_) | WatchRequest::Shared(_)) => Answers::Eventually,
            Self::Attach(AttachRequest::Observe(_), _)
            | Self::Watch(WatchRequest::Config(_))
            | Self::Jobs(..)
            | Self::Triggers(_)
            | Self::Bot(_) => Answers::Promptly,
        }
    }
}
