//! Doctor probes: checks that spawn a child process or touch the network.
//!
//! Each probe is identified so its `Checking` placeholder rows can be replaced
//! when it finishes. Hosts spawn [`run_probe`] and poll the task; nothing here
//! blocks the caller.

use std::{process::Stdio, sync::Arc, time::Duration};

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
use crate::{
    antigravity_runtime::auth::{AntigravityProbeError, AntigravityStatus},
    claude_runtime::auth::ClaudeProbeSnapshot,
    config::Config,
    devin_runtime::auth::{DevinProbeError, DevinStatus},
    kiro_runtime::{auth::KiroStatus, executable::KiroExecutableError},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DoctorProbeId {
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
    /// `rtk --version`.
    Rtk,
    /// The running daemon's handshake and status, its socket, service, and
    /// environment, observed without starting one.
    Daemon,
}

#[derive(Debug)]
pub(crate) enum DoctorProbeOutcome {
    ProviderEndpoint {
        provider: String,
        health: ProviderModelHealth,
    },
    Claude(ClaudeProbeSnapshot),
    Antigravity(Result<AntigravityStatus, AntigravityProbeError>),
    Devin(Result<DevinStatus, DevinProbeError>),
    Kiro(Result<KiroStatus, KiroExecutableError>),
    Rtk {
        available: bool,
    },
    Daemon(super::daemon_observe::DaemonObservation),
    /// The task was aborted or panicked before producing a result.
    Failed(DoctorProbeId),
    /// The host stopped waiting.
    TimedOut(DoctorProbeId),
}

/// Whether live probes may run. `Disabled` keeps child processes and the
/// network out of unit tests, mirroring `/limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DoctorProbeGate {
    Live,
    Disabled,
}

/// Probes this host should spawn: the active OpenAI-compatible endpoint when
/// it is probeable, any other host the user configured an endpoint for, plus
/// the Claude Code, Antigravity, Devin and Kiro binaries, rtk unless
/// `[behavior].rtk` is off, and the daemon. Built-in defaults for unused keyless hosts are not
/// probed; those would fail `rho doctor` on machines that never run them.
///
/// `active_provider` is the host the session is using, empty when it names
/// none. That can differ from the conversation model's provider when a
/// `--provider` override was not saved or a model switch did not persist.
pub(crate) fn plan_probes(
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
    if config.rtk {
        probes.push(DoctorProbeId::Rtk);
    }
    probes.push(DoctorProbeId::Daemon);
    probes
}

pub(crate) async fn run_probe(
    id: DoctorProbeId,
    store: Arc<dyn CredentialStore>,
) -> DoctorProbeOutcome {
    match id {
        DoctorProbeId::ProviderEndpoint { provider, endpoint } => {
            let name = provider.clone();
            let probe =
                async move { probe_provider_models(&name, &endpoint, store.as_ref()).await };
            // The probe chooses its own credentials. Don't read them twice.
            let may_renew = provider::provider_descriptor(&provider).is_some_and(|host| {
                host.auth_modes().any(|mode| {
                    matches!(
                        mode.auth_kind,
                        provider::ProviderAuthKind::KimiOAuth { .. }
                            | provider::ProviderAuthKind::MetaOAuth { .. }
                    )
                })
            });
            let health = if may_renew {
                tokio::spawn(probe)
                    .await
                    .unwrap_or_else(|_| ProviderModelHealth::InvalidResponse {
                        error: "model probe interrupted".into(),
                    })
            } else {
                probe.await
            };
            DoctorProbeOutcome::ProviderEndpoint { provider, health }
        }
        DoctorProbeId::Claude => {
            DoctorProbeOutcome::Claude(crate::claude_runtime::auth::probe_snapshot().await)
        }
        DoctorProbeId::Antigravity => {
            DoctorProbeOutcome::Antigravity(crate::antigravity_runtime::auth::query().await)
        }
        DoctorProbeId::Devin => {
            DoctorProbeOutcome::Devin(crate::devin_runtime::auth::query().await)
        }
        DoctorProbeId::Kiro => DoctorProbeOutcome::Kiro(crate::kiro_runtime::auth::query().await),
        DoctorProbeId::Rtk => DoctorProbeOutcome::Rtk {
            available: probe_rtk().await,
        },
        DoctorProbeId::Daemon => DoctorProbeOutcome::Daemon(super::daemon_observe::observe().await),
    }
}

/// Same budget as the `rho-agent-tools` RTK probe. A hung `--version` must not
/// consume the whole `rho doctor` deadline.
const RTK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

async fn probe_rtk() -> bool {
    let mut command = tokio::process::Command::new("rtk");
    command.arg("--version");
    probe_rtk_command(command, RTK_PROBE_TIMEOUT).await
}

async fn probe_rtk_command(mut command: tokio::process::Command, budget: Duration) -> bool {
    use tokio::io::AsyncReadExt;

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let mut stdout = child.stdout.take();
    let collect = async {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buf).await;
        }
        let status = child.wait().await.ok()?;
        Some((status.success(), buf))
    };
    match tokio::time::timeout(budget, collect).await {
        Ok(Some((true, buf))) => rtk_version_supports_rewrite(&String::from_utf8_lossy(&buf)),
        Ok(_) => false,
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            false
        }
    }
}

/// Keep in sync with the RTK version gate behind `ShellToolOptions::rtk` in
/// `rho-agent-tools`, whose `rtk` module is private.
fn rtk_version_supports_rewrite(version: &str) -> bool {
    let version = version
        .trim()
        .strip_prefix("rtk ")
        .unwrap_or(version.trim());
    let mut parts = version.split('.');
    let (Some(Ok(major)), Some(Ok(minor)), Some(Ok(_patch))) = (
        parts.next().map(str::parse::<u64>),
        parts.next().map(str::parse::<u64>),
        parts
            .next()
            .and_then(|part| part.split_whitespace().next())
            .map(str::parse::<u64>),
    ) else {
        return true;
    };
    major > 0 || minor >= 23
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
pub(crate) fn probe_checks(
    outcome: &DoctorProbeOutcome,
    active_provider: &str,
) -> Vec<DoctorCheck> {
    match outcome {
        DoctorProbeOutcome::ProviderEndpoint { provider, health } => {
            vec![checks::endpoint_check(provider, health, active_provider)]
        }
        DoctorProbeOutcome::Claude(snapshot) => checks::claude_checks(snapshot),
        DoctorProbeOutcome::Antigravity(status) => vec![checks::antigravity_check(status)],
        DoctorProbeOutcome::Devin(status) => vec![checks::devin_check(status)],
        DoctorProbeOutcome::Kiro(status) => vec![checks::kiro_check(status)],
        DoctorProbeOutcome::Rtk { available } => vec![checks::rtk_check(*available)],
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
/// does. Unused configured hosts stay informational; Claude and rtk stay
/// warnings because they are optional runtimes, and the daemon rows warn as
/// they do for a daemon that does not answer.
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
        DoctorProbeId::Claude | DoctorProbeId::Rtk | DoctorProbeId::Daemon => DoctorStatus::Warn,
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
        DoctorProbeId::Rtk => vec![(DoctorCheckId::Rtk, checks::RTK_LABEL.into())],
        DoctorProbeId::Daemon => super::daemon::ROWS
            .iter()
            .map(|(id, label)| (id.clone(), (*label).into()))
            .collect(),
    }
}

#[cfg(test)]
#[path = "probes_tests.rs"]
mod tests;
