//! Which calls only read, so that a connection the daemon's shutdown closes
//! may abandon them ([`crate::server_in_flight`]), and which may change
//! something, so that it never does. Each match names every call, so a new
//! one has to choose. No match can catch a new field on a call that is
//! already [`Effect::Reads`], so check what its handler does with it.

use crate::{
    server_bot::BotCall,
    server_browser::BrowserCall,
    server_calls::ServiceCall,
    server_device::DeviceCall,
    server_global_files::GlobalFilesCall,
    server_host::HostCall,
    server_host_forge::ForgeCall,
    server_host_fs::FsCall,
    server_host_git::GitCall,
    server_mesh::MeshCall,
    server_queue::QueueCall,
    server_settings::WatchRequest,
    server_skills::SkillsCall,
    server_streams::{AttachRequest, StreamRequest},
    server_sync::SyncCall,
    server_triggers::TriggerCall,
};

/// What a call does to anything that outlives its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Nothing that matters: dropping its future at any point where it
    /// waits, or ending the process under what it left on a blocking thread,
    /// loses only the answer. It may fill a cache whose writes are atomic,
    /// as the session index's transactions are.
    Reads,
    /// Something, or it is not certain that it does not. So does a call that
    /// may refresh a sign-in, whose old token is then spent, and one that
    /// runs a program that is not rho's own, such as a forge adapter, a
    /// login shell or a git filter: dropping the call kills it part-way.
    Changes,
}

impl ServiceCall {
    pub(crate) fn effect(&self) -> Effect {
        match self {
            Self::Status
            | Self::SessionMcp(_)
            | Self::SessionMcpCatalog(_)
            | Self::SessionProcesses(_)
            | Self::ListSessionBackground
            | Self::SessionBackgroundEnded(_)
            | Self::InspectSession(_)
            | Self::ReportSession(_)
            | Self::SessionTree(_)
            | Self::PreviewSessionRewind(_)
            | Self::ListSessions(_)
            | Self::ListSessionsDetailed(_)
            | Self::ListOwnedSessions(_)
            | Self::SearchSessions(_)
            | Self::SessionEvidence(_)
            | Self::ReadUsageHistory(_)
            | Self::ListProviders(_)
            | Self::GetCliProxyApi(_)
            | Self::ListAuths(_)
            | Self::ListMcpServers(_)
            | Self::GetMcpStatus(_)
            | Self::GetMcpConfig(_)
            | Self::GetMcpSecretStatus(_)
            | Self::ListHooks(_)
            | Self::ReadHooksFile(_)
            | Self::GetHooksConfig(_)
            | Self::ListAgents(_)
            | Self::ReadAgentFile(_)
            | Self::ListExtensions(_)
            | Self::ListPlugins(_)
            | Self::ConfigSchema
            | Self::GetConfigTable(_) => Effect::Reads,
            // On a session the daemon has not loaded, these restore its
            // worktree for the read and remove it again.
            Self::SessionHistory(_) | Self::SessionToolOutput(_) => Effect::Changes,
            // They ask a provider or an MCP server, and may refresh the
            // sign-in to it.
            Self::ReadLimits(..) | Self::SessionMcpResource(_) | Self::SessionMcpComplete(_) => {
                Effect::Changes
            }
            // They may ask a forge adapter, or `gh` with the user's sign-in.
            Self::ListSessionPullRequests(_) | Self::ShowSessionPullRequest(_) => Effect::Changes,
            // A runtime's own program may refresh its sign-in as it says
            // whether it has one.
            Self::ListRuntimes(_) => Effect::Changes,
            // Its git may run the repository's filters, but the daemon's stop
            // ends it part-way too, and each list a client left behind would
            // hold up the next for as long as it takes.
            Self::ListWorktrees(_) => Effect::Reads,
            // It writes objects also in a dry run.
            Self::PruneWorktrees(_) => Effect::Changes,
            // It starts the server it probes.
            Self::ProbeMcpServer(_) => Effect::Changes,
            Self::Stop
            | Self::Restart
            | Self::Replace(_)
            | Self::NewSession(_)
            | Self::InheritStartedSessions(_)
            | Self::ForkSession(_)
            | Self::PromptSession(_)
            | Self::PromptSent(_)
            | Self::CancelSession(_)
            | Self::SteerSession(_)
            | Self::UnsteerSession(_)
            | Self::AnswerSession(_)
            | Self::AnswerQuestion(_)
            | Self::AnswerQuestionByAgent(_)
            | Self::ControlAct(_)
            | Self::HoldSession(_)
            | Self::SurfaceAction(_)
            | Self::ConfigureSession(_)
            | Self::SessionMcpReload(_)
            | Self::SessionBackgroundStop(_)
            | Self::SessionBackgroundHold(_)
            | Self::LinkSessionPullRequest(_)
            | Self::UnlinkSessionPullRequest(_)
            | Self::RewindSession(_)
            | Self::ReloadSessionHooks(_)
            | Self::RefreshSessionCommands(_)
            | Self::RenameSession(_)
            | Self::MarkSession(_)
            | Self::PlaceSession(_)
            | Self::SeeSession(_)
            | Self::DeleteSession(_)
            | Self::DeleteWorktrees(_)
            | Self::MonitorGet(_)
            | Self::MonitorValidate(_)
            | Self::MonitorEnable(_)
            | Self::SetCliProxyApi(_)
            | Self::SaveAuthKey(_)
            | Self::LogoutAuth(_)
            | Self::SetMcpConfig(_)
            | Self::SetMcpSecret(_)
            | Self::DeleteMcpSecret(_)
            | Self::WriteHooksFile(_)
            | Self::SetHooksConfig(_)
            | Self::SetHooksTrust(_)
            | Self::SetAgentModel(_)
            | Self::WriteAgentFile(_)
            | Self::DeleteAgentFile(_)
            | Self::PrepareExtension(_)
            | Self::ApplyExtension(_)
            | Self::SetExtensionEnabled(_)
            | Self::SetExtensionSetting(_)
            | Self::InstallPlugin(_)
            | Self::UpdatePlugins(_)
            | Self::SetPluginEnabled(_)
            | Self::RemovePlugin(_)
            | Self::CancelLogin(_)
            | Self::CompleteMcpLogin(_)
            | Self::ChooseStore(_)
            | Self::RegisterConfig(_)
            | Self::SetConfig(_)
            | Self::SetConfigTable(_)
            | Self::SharedStart(_)
            | Self::SharedStop(_)
            | Self::SharedSet(_)
            | Self::SharedOnlyHere(_)
            | Self::SharedFollow(_)
            | Self::RefreshModels(_) => Effect::Changes,
            Self::Queue(call) => call.effect(),
            Self::GlobalFiles(call) => call.effect(),
            Self::Skills(call) => call.effect(),
            Self::Sync(call) => call.effect(),
            Self::Browser(call) => call.effect(),
            Self::Mesh(call) => call.effect(),
            Self::Host(call) => call.effect(),
            Self::Triggers(call) => call.effect(),
            Self::Bot(call) => call.effect(),
        }
    }
}

impl TriggerCall {
    fn effect(&self) -> Effect {
        match self {
            Self::Save(_) | Self::Remove(_) | Self::Pause(_) | Self::Run(_) => Effect::Changes,
        }
    }
}

impl BotCall {
    fn effect(&self) -> Effect {
        match self {
            // They ask Discord with a token that no use spends.
            Self::Channels(_) | Self::ChannelWriters(_) => Effect::Reads,
            Self::Removal(_) => Effect::Reads,
            Self::LinkedFolder(_) | Self::LinkedRead(_) => Effect::Reads,
            Self::Add(_)
            | Self::Set(_)
            | Self::Open(_)
            | Self::DiscordAdd(_)
            | Self::DiscordRemove(_)
            | Self::Remove(_)
            | Self::ChannelAdd(_)
            | Self::ChannelOpen(_)
            | Self::ChannelRemove(_)
            | Self::ChannelLead(_)
            | Self::ChannelLevel(_)
            | Self::ChannelWorkApproval(_)
            | Self::ChannelPostApproval(_)
            | Self::ChannelDefaultMode(_)
            | Self::ChannelShellAccess(_)
            | Self::ChannelWebAccess(_)
            | Self::ChannelCanRead(_) => Effect::Changes,
        }
    }
}

impl QueueCall {
    fn effect(&self) -> Effect {
        match self {
            Self::Read(_) => Effect::Reads,
            Self::Remove(_) | Self::SendNow(_) => Effect::Changes,
        }
    }
}

impl GlobalFilesCall {
    fn effect(&self) -> Effect {
        match self {
            Self::ReadInstructions(_) | Self::ListModelPrompts(_) | Self::ListTemplates(_) => {
                Effect::Reads
            }
            Self::WriteInstructions(_)
            | Self::WriteModelPrompt(_)
            | Self::DeleteModelPrompt(_)
            | Self::WriteTemplate(_)
            | Self::DeleteTemplate(_) => Effect::Changes,
        }
    }
}

impl SkillsCall {
    fn effect(&self) -> Effect {
        match self {
            Self::List(_) | Self::Read(_) => Effect::Reads,
            Self::Write(_) | Self::Delete(_) => Effect::Changes,
        }
    }
}

impl SyncCall {
    fn effect(&self) -> Effect {
        match self {
            // The reads among them issue a one-time key, or sweep the
            // journal of the last import as they read it.
            Self::Recipient(_)
            | Self::Export(_)
            | Self::Compare(_)
            | Self::ImportKeys(_)
            | Self::Status(_)
            | Self::Revert(_)
            | Self::Discard(_) => Effect::Changes,
        }
    }
}

impl BrowserCall {
    fn effect(&self) -> Effect {
        match self {
            Self::FrameAck(_)
            | Self::Unwatch(_)
            | Self::Input(_)
            | Self::Navigate(_)
            | Self::Tab(_)
            | Self::Control(_)
            | Self::Viewport(_)
            | Self::Close(_) => Effect::Changes,
        }
    }
}

impl MeshCall {
    fn effect(&self) -> Effect {
        match self {
            Self::List(_) | Self::GrantGet(_) => Effect::Reads,
            Self::LinkCode(_)
            | Self::Link(_)
            | Self::Unlink(_)
            | Self::GrantSet(_)
            | Self::GrantUpdate(_)
            | Self::Listen(_)
            | Self::Rename(_)
            | Self::Ping(_)
            | Self::Unlinked(_)
            | Self::GrantReport(_)
            | Self::Away(_)
            | Self::Notices(_)
            | Self::DeviceMint(_)
            | Self::AcceptVouched(_)
            | Self::LinkAll(_)
            | Self::VouchLink(_)
            | Self::LinkMint(_)
            | Self::RemoveEverywhere(_)
            | Self::SharedExchange(_)
            | Self::UnlinkPeer(_)
            | Self::DeviceRevoke(_) => Effect::Changes,
        }
    }
}

impl HostCall {
    fn effect(&self) -> Effect {
        match self {
            // They may run the user's login shell.
            Self::Info(_) | Self::UpdateCheck(_) => Effect::Changes,
            // A read takes what it answers off its stream. It ends by
            // itself: the streams close as the connection stops reading.
            Self::Read(_) => Effect::Changes,
            // The agent's own check may refresh its sign-in.
            Self::RuntimeSignInStatus(_) => Effect::Changes,
            Self::Close(_)
            | Self::GuestCreate(_)
            | Self::GuestStatus(_)
            | Self::GuestRevoke(_)
            | Self::GuestInstall(_)
            | Self::Update(_)
            | Self::UpdateResult(_)
            | Self::InstallRuntime(_)
            | Self::RuntimeLogout(_)
            | Self::RuntimeLoginCode(_)
            | Self::Shell(_) => Effect::Changes,
            Self::Fs(call) => call.effect(),
            Self::Git(call) => call.effect(),
            Self::Forge(call) => call.effect(),
            Self::Device(call) => call.effect(),
        }
    }
}

impl FsCall {
    fn effect(&self) -> Effect {
        match self {
            Self::Look(_) | Self::Read(_) | Self::IsFile(_) => Effect::Reads,
            // Its git runs in the environment of the user's login shell,
            // which it may have to run first.
            Self::Files(_) => Effect::Changes,
            Self::Write(_) | Self::MakeFolder(_) | Self::RemoveEmptyFolder(_) => Effect::Changes,
        }
    }
}

impl GitCall {
    fn effect(&self) -> Effect {
        match self {
            // They may run the user's login shell first, and a diff the
            // repository's own filters.
            Self::Repos(_) | Self::Diff(_) => Effect::Changes,
            Self::Clone(_) => Effect::Changes,
        }
    }
}

impl ForgeCall {
    fn effect(&self) -> Effect {
        match self {
            // They run `gh` or a forge adapter, which may refresh a sign-in.
            Self::List(_)
            | Self::Status(_)
            | Self::Diff(_)
            | Self::Artifacts(_)
            | Self::Show(_) => Effect::Changes,
            Self::ActByHost(_) | Self::Act(_) | Self::Fetch(_) => Effect::Changes,
        }
    }
}

impl DeviceCall {
    fn effect(&self) -> Effect {
        match self {
            Self::List(_) | Self::Revokes(_) => Effect::Reads,
            Self::Pair(_)
            | Self::Revoke(_)
            | Self::PushRegister(_)
            | Self::PushUnregister(_)
            | Self::PushReload(_)
            | Self::Vouch(_)
            | Self::RevokeEverywhere(_)
            | Self::RevokesDismiss(_) => Effect::Changes,
        }
    }
}

impl StreamRequest {
    pub(crate) fn effect(&self) -> Effect {
        match self {
            Self::Watch(WatchRequest::Config(_) | WatchRequest::Models(_))
            | Self::Jobs(..)
            | Self::Triggers(_)
            | Self::Bot(_) => Effect::Reads,
            // `SharedStore::get` may save recovered state and write
            // `config.toml`.
            Self::Watch(WatchRequest::Shared(_)) => Effect::Changes,
            // An observe restores a worktree as `rho/session/history` does.
            Self::Attach(AttachRequest::Attach(_) | AttachRequest::Observe(_), _)
            | Self::ProviderSetup(_)
            | Self::Login(_)
            | Self::McpLogin(_)
            | Self::RuntimeLogin(..)
            | Self::BrowserWatch(_) => Effect::Changes,
        }
    }
}
