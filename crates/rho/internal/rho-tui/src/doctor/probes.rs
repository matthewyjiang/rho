//! Doctor probes: checks that spawn a child process or touch the network.
//!
//! Each probe is identified so its `Checking` placeholder rows can be replaced
//! when it finishes. Hosts spawn [`run_probe`] and poll the task; nothing here
//! blocks the caller.

use std::sync::Arc;

use rho_providers::{
    credentials::CredentialStore,
    model::provider_models::{probe_provider_models, ProviderModelHealth},
    provider,
};
use url::Url;

use super::{
    checks,
    report::{DoctorCheck, DoctorCheckId, DoctorStatus},
};
use rho_other_agents::{
    antigravity_runtime::auth::{AntigravityProbeError, AntigravityStatus},
    claude_runtime::auth::ClaudeProbeSnapshot,
    devin_runtime::auth::{DevinProbeError, DevinStatus},
    kiro_runtime::{auth::KiroStatus, executable::KiroExecutableError},
};
use rho_sessions::config::Config;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DoctorProbeId {
    ProviderEndpoint {
        provider: String,
        endpoint: Url,
    },
    /// `claude auth status` and `--version` through `claude-agent-acp --cli`.
    Claude,
    /// `agy --version` and `agy models`.
    Antigravity,
    /// `devin --version` and `devin auth status`.
    Devin,
    /// `kiro-cli --version` and `kiro-cli whoami`.
    Kiro,
    /// The running daemon's handshake and status, its socket, service, and
    /// environment, observed without starting one.
    Daemon,
}

#[derive(Debug)]
pub enum DoctorProbeOutcome {
    ProviderEndpoint {
        provider: String,
        health: ProviderModelHealth,
    },
    Claude(ClaudeProbeSnapshot),
    Antigravity(Result<AntigravityStatus, AntigravityProbeError>),
    Devin(Result<DevinStatus, DevinProbeError>),
    Kiro(Result<KiroStatus, KiroExecutableError>),
    Daemon(super::daemon_observe::DaemonObservation),
    /// The task was aborted or panicked before producing a result.
    Failed(DoctorProbeId),
    /// The host stopped waiting.
    TimedOut(DoctorProbeId),
}

/// Whether live probes may run. `Disabled` keeps child processes and the
/// network out of unit tests, mirroring `/limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoctorProbeGate {
    Live,
    Disabled,
}

/// Probes this host should spawn: the active OpenAI-compatible endpoint when
/// it is probeable, any other host the user configured an endpoint for, plus
/// the Claude Code, Antigravity, Devin and Kiro binaries and the daemon.
/// Built-in defaults for unused keyless hosts are not probed; those would
/// fail `rho doctor` on machines that never run them.
///
/// `active_provider` is the host the session is using, empty when it names
/// none. That can differ from the conversation model's provider when a
/// `--provider` override was not saved or a model switch did not persist.
pub fn plan_probes(
    config: &Config,
    active_provider: &str,
    gate: DoctorProbeGate,
) -> Vec<DoctorProbeId> {
    match gate {
        DoctorProbeGate::Disabled => return Vec::new(),
        DoctorProbeGate::Live => {}
    }
    let mut probes = provider::providers()
        .iter()
        .filter(|descriptor| {
            descriptor.probes_configured_endpoint()
                && (descriptor.name == active_provider
                    || config
                        .configured_provider_endpoint(descriptor.name)
                        .is_some())
        })
        .filter_map(|descriptor| {
            config
                .resolved_provider_endpoint(descriptor.name)
                .map(|endpoint| DoctorProbeId::ProviderEndpoint {
                    provider: descriptor.name.into(),
                    endpoint,
                })
        })
        .collect::<Vec<_>>();
    probes.push(DoctorProbeId::Claude);
    probes.push(DoctorProbeId::Antigravity);
    probes.push(DoctorProbeId::Devin);
    probes.push(DoctorProbeId::Kiro);
    probes.push(DoctorProbeId::Daemon);
    probes
}

pub async fn run_probe(id: DoctorProbeId, store: Arc<dyn CredentialStore>) -> DoctorProbeOutcome {
    match id {
        DoctorProbeId::ProviderEndpoint { provider, endpoint } => {
            let health = probe_provider_models(&provider, &endpoint, store.as_ref()).await;
            DoctorProbeOutcome::ProviderEndpoint { provider, health }
        }
        DoctorProbeId::Claude => DoctorProbeOutcome::Claude(
            rho_other_agents::claude_runtime::auth::probe_snapshot().await,
        ),
        DoctorProbeId::Antigravity => DoctorProbeOutcome::Antigravity(
            rho_other_agents::antigravity_runtime::auth::query().await,
        ),
        DoctorProbeId::Devin => {
            DoctorProbeOutcome::Devin(rho_other_agents::devin_runtime::auth::query().await)
        }
        DoctorProbeId::Kiro => {
            DoctorProbeOutcome::Kiro(rho_other_agents::kiro_runtime::auth::query().await)
        }
        DoctorProbeId::Daemon => DoctorProbeOutcome::Daemon(super::daemon_observe::observe().await),
    }
}

/// Rows a probe will fill in, as `Checking` placeholders until it finishes.
pub(crate) fn placeholder_checks(id: &DoctorProbeId) -> Vec<DoctorCheck> {
    probe_rows(id)
        .into_iter()
        .map(|(check_id, label)| {
            DoctorCheck::new(check_id, label, DoctorStatus::Checking, "checking")
        })
        .collect()
}

/// Rows that replace a probe's placeholders.
pub fn probe_checks(outcome: &DoctorProbeOutcome, active_provider: &str) -> Vec<DoctorCheck> {
    match outcome {
        DoctorProbeOutcome::ProviderEndpoint { provider, health } => {
            vec![checks::endpoint_check(provider, health, active_provider)]
        }
        DoctorProbeOutcome::Claude(snapshot) => checks::claude_checks(snapshot),
        DoctorProbeOutcome::Antigravity(status) => vec![checks::antigravity_check(status)],
        DoctorProbeOutcome::Devin(status) => vec![checks::devin_check(status)],
        DoctorProbeOutcome::Kiro(status) => vec![checks::kiro_check(status)],
        DoctorProbeOutcome::Daemon(observation) => observation.rows(),
        DoctorProbeOutcome::Failed(id) => failed_rows(
            id,
            active_provider,
            "probe failed",
            "the probe stopped before it produced a result",
        ),
        DoctorProbeOutcome::TimedOut(id) => failed_rows(
            id,
            active_provider,
            "timed out",
            "the probe did not finish in time",
        ),
    }
}

/// Active endpoint timeouts and panics fail CI the same way `Unreachable`
/// does. Unused configured hosts stay informational. Claude and daemon
/// failures are warnings.
fn failed_rows(
    id: &DoctorProbeId,
    active_provider: &str,
    summary: &str,
    hint: &str,
) -> Vec<DoctorCheck> {
    let status = match id {
        DoctorProbeId::ProviderEndpoint { provider, .. } if provider == active_provider => {
            DoctorStatus::Fail
        }
        DoctorProbeId::ProviderEndpoint { .. } => DoctorStatus::Info,
        DoctorProbeId::Claude | DoctorProbeId::Daemon => DoctorStatus::Warn,
        DoctorProbeId::Antigravity | DoctorProbeId::Devin | DoctorProbeId::Kiro => {
            DoctorStatus::Info
        }
    };
    probe_rows(id)
        .into_iter()
        .map(|(check_id, label)| DoctorCheck::new(check_id, label, status, summary).with_hint(hint))
        .collect()
}

fn probe_rows(id: &DoctorProbeId) -> Vec<(DoctorCheckId, String)> {
    match id {
        DoctorProbeId::ProviderEndpoint { provider, .. } => vec![(
            DoctorCheckId::ProviderEndpoint {
                provider: provider.clone(),
            },
            checks::endpoint_label(provider),
        )],
        DoctorProbeId::Claude => vec![
            (DoctorCheckId::ClaudeAuth, checks::CLAUDE_AUTH_LABEL.into()),
            (
                DoctorCheckId::ClaudeBinary,
                checks::CLAUDE_BINARY_LABEL.into(),
            ),
        ],
        DoctorProbeId::Antigravity => {
            vec![(DoctorCheckId::Antigravity, checks::ANTIGRAVITY_LABEL.into())]
        }
        DoctorProbeId::Devin => vec![(DoctorCheckId::Devin, checks::devin_label())],
        DoctorProbeId::Kiro => vec![(DoctorCheckId::Kiro, checks::kiro_label())],
        DoctorProbeId::Daemon => super::daemon::ROWS
            .iter()
            .map(|(id, label)| (id.clone(), (*label).into()))
            .collect(),
    }
}

#[cfg(test)]
#[path = "probes_tests.rs"]
mod tests;
