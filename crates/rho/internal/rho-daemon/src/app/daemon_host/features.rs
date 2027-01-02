//! What the daemon names in its hello ([`DaemonFeature`]): what it always
//! does, and what depends on its state now.

use std::collections::BTreeSet;

use rho_protocol::DaemonFeature;

/// Every [`DaemonFeature`] this daemon does whatever its state, and
/// [`DaemonFeature::Browser`] only when built with the `browser` feature.
fn always() -> BTreeSet<DaemonFeature> {
    let mut features = BTreeSet::from([
        DaemonFeature::AgentDone,
        DaemonFeature::AgentPromptSteers,
        DaemonFeature::AgentRuntimes,
        DaemonFeature::AnswerFingerprints,
        DaemonFeature::ControlAct,
        DaemonFeature::CustomOrder,
        DaemonFeature::DaemonUpdate,
        DaemonFeature::DaemonUpdateCheck,
        DaemonFeature::ReleaseChannels,
        DaemonFeature::DeferredToolOutput,
        DaemonFeature::DeviceLimits,
        DaemonFeature::Devices,
        DaemonFeature::EndedBackground,
        DaemonFeature::DevicesInBridgeStore,
        DaemonFeature::EntryCursors,
        DaemonFeature::ForgeDiff,
        DaemonFeature::ForgeShow,
        DaemonFeature::Forges,
        DaemonFeature::GrantUpdates,
        DaemonFeature::Bot,
        DaemonFeature::MultipleBots,
        DaemonFeature::BotLook,
        DaemonFeature::BotDiscordPicture,
        DaemonFeature::GuestHost,
        DaemonFeature::GuestPackInstall,
        DaemonFeature::Host,
        DaemonFeature::HostForge,
        DaemonFeature::HostFs,
        DaemonFeature::HostFsWrite,
        DaemonFeature::HostGit,
        DaemonFeature::HostShell,
        DaemonFeature::HostKeptShells,
        DaemonFeature::HostStreamQueuedReads,
        DaemonFeature::HostShellForeground,
        DaemonFeature::JobChanges,
        DaemonFeature::LinkedJobChanges,
        DaemonFeature::JoinOnce,
        DaemonFeature::LinkedBot,
        DaemonFeature::MachineStarter,
        DaemonFeature::McpStatus,
        DaemonFeature::Mesh,
        DaemonFeature::MessageOrigins,
        DaemonFeature::NewSessionPermissionMode,
        DaemonFeature::RuntimeDefaults,
        DaemonFeature::PersonRuntimeOptions,
        DaemonFeature::PromptQueue,
        DaemonFeature::PromptRetries,
        DaemonFeature::PromptSteers,
        DaemonFeature::PromptAbout,
        DaemonFeature::PromptedBy,
        DaemonFeature::ReplayWindows,
        DaemonFeature::RepoWorktrees,
        DaemonFeature::RuntimeOptions,
        DaemonFeature::RuntimeSignIn,
        DaemonFeature::SendNow,
        DaemonFeature::SessionPlace,
        DaemonFeature::SessionSeen,
        DaemonFeature::SetupModels,
        DaemonFeature::SharedChecks,
        DaemonFeature::SharedSetup,
        DaemonFeature::StartedSessionReasoning,
        DaemonFeature::StartedSessionRuntimes,
        DaemonFeature::StartedSessionsInherit,
        DaemonFeature::SteerAttachments,
        DaemonFeature::SteerModeCaps,
        DaemonFeature::SteerRetries,
        DaemonFeature::StoppingNotice,
        DaemonFeature::SessionExport,
        DaemonFeature::StoredMcpSecrets,
        DaemonFeature::SwitchKeepsAgent,
        DaemonFeature::SystemPrompts,
        DaemonFeature::ToldStarter,
        DaemonFeature::TriggerAgentAndMode,
        DaemonFeature::TriggerDailyLimit,
        DaemonFeature::TriggerOnce,
        DaemonFeature::Triggers,
        DaemonFeature::HeldQuestions,
        DaemonFeature::UniqueInputIds,
        DaemonFeature::WorktreeDelete,
    ]);
    if cfg!(feature = "browser") {
        features.insert(DaemonFeature::Browser);
    }
    features
}

impl super::DaemonHost {
    /// Name optional services only when they are ready to take calls.
    pub(super) fn features_now(&self) -> BTreeSet<DaemonFeature> {
        let mut features = always();
        if self.machine.uploads.available() {
            features.insert(DaemonFeature::SessionUploads);
            features.insert(DaemonFeature::UploadNames);
        }
        if self.push.is_on() {
            features.insert(DaemonFeature::Push);
        }
        features
    }
}

#[cfg(test)]
#[path = "features_tests.rs"]
mod tests;
