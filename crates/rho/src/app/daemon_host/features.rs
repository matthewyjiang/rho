//! What the daemon names in its hello ([`DaemonFeature`]): what it always
//! does, and what depends on its state now.

use std::collections::BTreeSet;

use rho_protocol::DaemonFeature;

/// Every [`DaemonFeature`] this daemon does whatever its state, and
/// [`DaemonFeature::Browser`] only when built with the `browser` feature.
fn always() -> BTreeSet<DaemonFeature> {
    let mut features = BTreeSet::from([
        DaemonFeature::AnswerFingerprints,
        DaemonFeature::ControlAct,
        DaemonFeature::DaemonUpdate,
        DaemonFeature::DaemonUpdateCheck,
        DaemonFeature::DeferredToolOutput,
        DaemonFeature::Devices,
        DaemonFeature::EndedBackground,
        DaemonFeature::DevicesInBridgeStore,
        DaemonFeature::EntryCursors,
        DaemonFeature::GrantUpdates,
        DaemonFeature::Host,
        DaemonFeature::HostForge,
        DaemonFeature::HostFs,
        DaemonFeature::HostGit,
        DaemonFeature::HostShell,
        DaemonFeature::HostStreamQueuedReads,
        DaemonFeature::HostShellForeground,
        DaemonFeature::JobChanges,
        DaemonFeature::JoinOnce,
        DaemonFeature::MachineStarter,
        DaemonFeature::McpStatus,
        DaemonFeature::Mesh,
        DaemonFeature::MessageOrigins,
        DaemonFeature::NewSessionPermissionMode,
        DaemonFeature::PersonRuntimeOptions,
        DaemonFeature::PromptRetries,
        DaemonFeature::ReplayWindows,
        DaemonFeature::RuntimeOptions,
        DaemonFeature::SessionSeen,
        DaemonFeature::SetupModels,
        DaemonFeature::StartedSessionReasoning,
        DaemonFeature::StartedSessionRuntimes,
        DaemonFeature::SteerAttachments,
        DaemonFeature::SteerRetries,
        DaemonFeature::StoppingNotice,
        DaemonFeature::SystemPrompts,
        DaemonFeature::ToldStarter,
        DaemonFeature::HeldQuestions,
        DaemonFeature::UniqueInputIds,
    ]);
    if cfg!(feature = "browser") {
        features.insert(DaemonFeature::Browser);
    }
    features
}

impl super::DaemonHost {
    /// What this daemon names in a hello now: [`always`], and
    /// [`DaemonFeature::Push`] only while push is set up, so an app offers
    /// push only then.
    pub(super) fn features_now(&self) -> BTreeSet<DaemonFeature> {
        let mut features = always();
        if self.push.is_on() {
            features.insert(DaemonFeature::Push);
        }
        features
    }
}

#[cfg(test)]
#[path = "features_tests.rs"]
mod tests;
