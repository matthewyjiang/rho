//! Instant doctor checks: functions from injected inputs to [`DoctorCheck`]s.
//!
//! Nothing here spawns a process or touches the network; those live in
//! `probes`. Path checks touch the filesystem because writability is what
//! they verify.

use std::{fs, path::Path};

use rho_providers::{
    auth::login_dispatch::ProviderAuthentication,
    credentials::CredentialStore,
    model::{
        catalog,
        provider_models::{cached_provider_models, ProviderModelHealth},
    },
    provider::{self, ProviderAuthKind, ProviderModelSource},
};

use super::{
    plural_suffix,
    report::{DoctorCheck, DoctorCheckId, DoctorStatus},
    DoctorMcp,
};
use crate::clipboard::ClipboardDoctorReport;
use rho_herdr::HerdrReporter;
use rho_other_agents::{
    antigravity_runtime::auth::{AntigravityProbeError, AntigravityStatus},
    claude_runtime::auth::ClaudeProbeSnapshot,
    devin_runtime::auth::{DevinProbeError, DevinStatus},
    kiro_runtime::auth::{KiroStatus, SignIn},
    kiro_runtime::executable::KiroExecutableError,
};
use rho_sessions::{
    config::{InternalAgentModelConfig, ModelKind, ProviderConfigs, RhoInternalAgentModel},
    plugins::{PluginLoadReport, PluginLoadSummary},
    prompt::model_prompts::{ModelPromptCatalog, NamedModel},
    tools::mcp::{McpLoadMode, McpSessionSummary},
};

pub(super) const CLAUDE_AUTH_LABEL: &str = "Claude Code authentication";
pub(super) const CLAUDE_BINARY_LABEL: &str = "Claude Code binary";
pub(super) const ANTIGRAVITY_LABEL: &str = "agy";
/// The `/doctor` row's name for Devin, marked while it is a preview.
pub(super) fn devin_label() -> String {
    rho_other_agents::agent_runtime::AgentRuntime::Devin
        .label()
        .into_owned()
}
/// The `/doctor` row's name for Kiro, marked while it is a preview.
pub(super) fn kiro_label() -> String {
    rho_other_agents::agent_runtime::AgentRuntime::Kiro
        .label()
        .into_owned()
}
pub(super) const RTK_LABEL: &str = "rtk";

/// One row per signed-in auth mode, plus the active mode so a missing key
/// warns. Unused providers without credentials are omitted; they are not
/// diagnostics, just the provider catalog. A store read error always shows.
/// The active mode is the one runtime resolves for `provider` and `auth`, so
/// a mismatched pair or legacy alias warns on the mode actually used.
/// `env_override` reports whether a mode's credentials come from the
/// environment; inject it so tests never read process env.
/// `not_set_up` names a mode that stores nothing and counts only once its
/// provider's config table records the login (an AWS login before
/// `/login aws-bedrock`); such a mode shows only when it is the active one.
pub(super) fn authentication_checks(
    store: &dyn CredentialStore,
    provider: &str,
    auth: &str,
    env_override: &dyn Fn(&str) -> bool,
    not_set_up: &dyn Fn(&str) -> bool,
) -> Vec<DoctorCheck> {
    let active_auth =
        provider::resolve_profile(provider, auth).map_or(auth, |profile| profile.auth_id());
    provider::providers()
        .iter()
        .flat_map(|descriptor| descriptor.auth_modes())
        .filter(|mode| mode.auth_kind != ProviderAuthKind::None)
        .filter(|mode| !not_set_up(mode.id) || mode.id == active_auth)
        .filter_map(|mode| {
            let id = DoctorCheckId::ProviderAuth {
                auth_mode: mode.id.into(),
            };
            let label = mode.login_label;
            let has = ProviderAuthentication::has_credentials(store, mode.id)
                .map(|has| has && !not_set_up(mode.id));
            match has {
                Ok(true) if env_override(mode.id) => Some(DoctorCheck::new(
                    id,
                    label,
                    DoctorStatus::Ok,
                    "authenticated via environment",
                )),
                Ok(true) => Some(DoctorCheck::new(
                    id,
                    label,
                    DoctorStatus::Ok,
                    "authenticated",
                )),
                Ok(false) if mode.id == active_auth => Some(
                    DoctorCheck::new(id, label, DoctorStatus::Warn, "missing")
                        .with_hint(format!("run /login {}", mode.id)),
                ),
                Ok(false) => None,
                Err(error) => Some(
                    DoctorCheck::new(id, label, DoctorStatus::Fail, "store unreadable")
                        .with_hint(format!(
                            "credential store could not be read: {error}; no secret values were inspected"
                        )),
                ),
            }
        })
        .collect()
}

pub(super) fn cache_checks() -> Vec<DoctorCheck> {
    provider::providers()
        .iter()
        .filter(|descriptor| descriptor.model_source == ProviderModelSource::CachedProviderModels)
        .map(|descriptor| {
            let count = cached_provider_models(descriptor.name).len();
            let id = DoctorCheckId::ModelCache {
                provider: descriptor.name.into(),
            };
            let label = format!("{} model cache", descriptor.display_name);
            if count > 0 {
                DoctorCheck::new(
                    id,
                    label,
                    DoctorStatus::Ok,
                    format!("{count} model{}", plural_suffix(count)),
                )
            } else {
                DoctorCheck::new(id, label, DoctorStatus::Info, "empty")
            }
        })
        .collect()
}

pub(super) fn claude_checks(claude: &ClaudeProbeSnapshot) -> Vec<DoctorCheck> {
    let auth = match &claude.auth {
        Ok(status) if status.logged_in => DoctorCheck::new(
            DoctorCheckId::ClaudeAuth,
            CLAUDE_AUTH_LABEL,
            DoctorStatus::Ok,
            status.account_summary(),
        ),
        Ok(_) => DoctorCheck::new(
            DoctorCheckId::ClaudeAuth,
            CLAUDE_AUTH_LABEL,
            DoctorStatus::Warn,
            "not signed in",
        )
        .with_hint("run /login claude-code"),
        Err(error) => DoctorCheck::new(
            DoctorCheckId::ClaudeAuth,
            CLAUDE_AUTH_LABEL,
            DoctorStatus::Warn,
            "unavailable",
        )
        .with_hint(error.clone()),
    };
    let binary = match &claude.version {
        Ok(version) => DoctorCheck::new(
            DoctorCheckId::ClaudeBinary,
            CLAUDE_BINARY_LABEL,
            DoctorStatus::Ok,
            version.clone(),
        ),
        Err(error) => DoctorCheck::new(
            DoctorCheckId::ClaudeBinary,
            CLAUDE_BINARY_LABEL,
            DoctorStatus::Warn,
            "unavailable",
        )
        .with_hint(error.clone()),
    };
    vec![auth, binary]
}

/// Informational when not installed or signed out; warns when an
/// installed agy cannot serve runs (too old, or the probe failed).
pub(super) fn antigravity_check(
    status: &Result<AntigravityStatus, AntigravityProbeError>,
) -> DoctorCheck {
    let id = DoctorCheckId::Antigravity;
    match status {
        Err(AntigravityProbeError::Missing(_)) => {
            DoctorCheck::new(id, ANTIGRAVITY_LABEL, DoctorStatus::Info, "not installed")
        }
        Err(error) => DoctorCheck::new(id, ANTIGRAVITY_LABEL, DoctorStatus::Warn, "unavailable")
            .with_hint(error.to_string()),
        Ok(status) if status.signed_in => DoctorCheck::new(
            id,
            ANTIGRAVITY_LABEL,
            DoctorStatus::Ok,
            status.description(),
        ),
        Ok(status) => DoctorCheck::new(
            id,
            ANTIGRAVITY_LABEL,
            DoctorStatus::Info,
            "not signed in (run /login antigravity)",
        )
        .with_hint(format!("agy {}", status.version)),
    }
}

/// Informational when not installed or signed out; warns when an installed
/// Devin CLI's state cannot be read.
pub(super) fn devin_check(status: &Result<DevinStatus, DevinProbeError>) -> DoctorCheck {
    let id = DoctorCheckId::Devin;
    match status {
        Err(DevinProbeError::Missing(_)) => {
            DoctorCheck::new(id, devin_label(), DoctorStatus::Info, "not installed")
        }
        Err(error) => DoctorCheck::new(id, devin_label(), DoctorStatus::Warn, "unavailable")
            .with_hint(error.to_string()),
        Ok(status) if status.signed_in => {
            DoctorCheck::new(id, devin_label(), DoctorStatus::Ok, status.description())
        }
        Ok(status) => DoctorCheck::new(
            id,
            devin_label(),
            DoctorStatus::Info,
            "not signed in (run /login devin)",
        )
        .with_hint(format!("devin {}", status.version)),
    }
}

/// Informational when not installed, signed out, or when `kiro-cli whoami`
/// said neither: only Kiro's own refusal stops a run.
pub(super) fn kiro_check(status: &Result<KiroStatus, KiroExecutableError>) -> DoctorCheck {
    let id = DoctorCheckId::Kiro;
    let status = match status {
        Err(KiroExecutableError::BinaryMissing { .. }) => {
            return DoctorCheck::new(id, kiro_label(), DoctorStatus::Info, "not installed")
        }
        Ok(status) => status,
    };
    match status.sign_in {
        SignIn::In => DoctorCheck::new(id, kiro_label(), DoctorStatus::Ok, status.description()),
        SignIn::Out | SignIn::Unknown => {
            DoctorCheck::new(id, kiro_label(), DoctorStatus::Info, status.description())
                .with_hint(status.program())
        }
    }
}

pub(super) fn endpoint_label(provider: &str) -> String {
    let display_name = provider::provider_descriptor(provider)
        .map(|descriptor| descriptor.display_name)
        .unwrap_or(provider);
    format!("{display_name} connection")
}

/// One row per probed host. Only the active provider fails or warns; unused
/// configured hosts, including `[providers.custom.*]`, stay informational so
/// `rho doctor` can gate CI on the selected setup.
pub(super) fn endpoint_check(
    provider: &str,
    health: &ProviderModelHealth,
    active_provider: &str,
) -> DoctorCheck {
    let id = DoctorCheckId::ProviderEndpoint {
        provider: provider.into(),
    };
    let label = endpoint_label(provider);
    let active = provider == active_provider;
    match health {
        ProviderModelHealth::ReachableWithModels { model_count } => DoctorCheck::new(
            id,
            label,
            DoctorStatus::Ok,
            format!(
                "reachable, {model_count} model{}",
                plural_suffix(*model_count)
            ),
        ),
        ProviderModelHealth::ReachableWithoutModels => DoctorCheck::new(
            id,
            label,
            if active {
                DoctorStatus::Warn
            } else {
                DoctorStatus::Info
            },
            "no models",
        )
        .with_hint("the endpoint is reachable but has no installed models"),
        ProviderModelHealth::Unreachable { error } => DoctorCheck::new(
            id,
            label,
            if active {
                DoctorStatus::Fail
            } else {
                DoctorStatus::Info
            },
            "unreachable",
        )
        .with_hint(error.clone()),
        ProviderModelHealth::InvalidResponse { error } => DoctorCheck::new(
            id,
            label,
            if active {
                DoctorStatus::Fail
            } else {
                DoctorStatus::Info
            },
            "invalid response",
        )
        .with_hint(error.clone()),
    }
}

pub(super) fn selected_model_check(
    provider: &str,
    model: &str,
    auth: &str,
    available_auths: &[String],
) -> DoctorCheck {
    let reference = provider::model_reference(provider, model);
    let available =
        catalog::resolve_model_selection_for_auths(&reference, provider, auth, available_auths)
            .is_ok();
    let id = DoctorCheckId::SelectedModel;
    if available {
        DoctorCheck::new(id, "Selected model", DoctorStatus::Ok, reference)
    } else {
        DoctorCheck::new(id, "Selected model", DoctorStatus::Fail, "unavailable")
            .with_hint(format!("{reference} using {auth} authentication"))
    }
}

/// The selected-model row of a machine nobody chose a conversation model
/// for, which no session that would run on it opens on.
pub(crate) fn model_not_set_up_check() -> DoctorCheck {
    DoctorCheck::new(
        DoctorCheckId::SelectedModel,
        "Selected model",
        DoctorStatus::Fail,
        "not set up",
    )
    .with_hint("run `rho` and choose one, or set `[model] provider` and `model` in config.toml")
}

/// Warns when Auto's classifier has no credentials for the auth it runs on,
/// which denies every request it reviews. Rho cannot tell whether a host
/// needs a key, so a keyless run is only noted.
pub(super) fn permission_classifier_check(
    selection: &RhoInternalAgentModel,
    providers: &ProviderConfigs,
    store: &dyn CredentialStore,
) -> DoctorCheck {
    let _scope = providers.thread_scope();
    let auth = selection.auth_for(providers, store);
    let host = &selection.provider;
    let reference = provider::model_reference(host, &selection.model);
    let row = |status, summary| {
        DoctorCheck::new(
            DoctorCheckId::PermissionClassifier,
            "Permission classifier",
            status,
            summary,
        )
    };
    if auth == provider::KEYLESS_AUTH {
        return row(DoctorStatus::Info, format!("{reference}, no key sent"))
            .with_hint(format!("run /login {host} if it needs one"));
    }
    let label = provider::resolve_auth_mode(&auth).map_or(&*auth, |(_, mode)| mode.login_label);
    match ProviderAuthentication::has_credentials(store, &auth) {
        Ok(true) if !providers.awaits_config_login(&auth) => {
            row(DoctorStatus::Ok, format!("{reference} using {label}"))
        }
        Ok(_) => row(DoctorStatus::Warn, format!("{reference}, {label} missing"))
            .with_hint(format!("Auto denies what it reviews; run /login {host}")),
        Err(_) => row(DoctorStatus::Fail, "store unreadable".into()),
    }
}

/// Warns when the permission screen's entry asks a model as the wrong kind,
/// judged by the decision models its provider listed at the last refresh, and
/// fails on an allow threshold out of range, which fails every screen. A
/// decision model's summary names the threshold it allows at.
pub(super) fn permission_screen_check(configured: &InternalAgentModelConfig) -> DoctorCheck {
    let id = DoctorCheckId::PermissionScreen;
    let label = "Permission screen model";
    let reference = configured.display_reference();
    let hint = format!("[internal_agents.permission-classifier-screen] names {reference}");
    let Some(selection) = configured.rho() else {
        return DoctorCheck::new(id, label, DoctorStatus::Ok, reference);
    };
    let allow_percent = match rho_sessions::decision::entry_kind(selection) {
        ModelKind::Decision => {
            match rho_sessions::permission_classifier::screen_allow_percent(selection) {
                Ok(percent) => Some(percent),
                Err(err) => {
                    return DoctorCheck::new(id, label, DoctorStatus::Fail, err.to_string())
                        .with_hint(hint);
                }
            }
        }
        ModelKind::Text => None,
    };
    if let Some(warning) = rho_sessions::permission_classifier::screen_warning(selection) {
        return DoctorCheck::new(id, label, DoctorStatus::Warn, warning).with_hint(hint);
    }
    let summary = match allow_percent {
        Some(percent) => format!("{reference}, allows at P(allow) {percent}%"),
        None => reference,
    };
    DoctorCheck::new(id, label, DoctorStatus::Ok, summary)
}

#[derive(Clone, Copy)]
pub(super) enum PathKind {
    File,
    Directory,
}

pub(super) fn path_check(
    id: DoctorCheckId,
    label: &str,
    path: &Path,
    kind: PathKind,
) -> DoctorCheck {
    let (status, summary) = if probe_writable(path, kind) {
        (DoctorStatus::Ok, "writable")
    } else {
        (DoctorStatus::Fail, "not writable")
    };
    DoctorCheck::new(id, label, status, summary).with_hint(path.display().to_string())
}

/// Lists every model prompt file that is not used, and why. Only one for the
/// selected model, or an unreadable folder, stops the sessions that would
/// run on it.
pub(super) fn model_prompts_check(
    catalog: anyhow::Result<ModelPromptCatalog>,
    selected: &NamedModel,
) -> DoctorCheck {
    let row = |status, summary: String| {
        DoctorCheck::new(
            DoctorCheckId::ModelPrompts,
            "Model prompts",
            status,
            summary,
        )
    };
    let catalog = match catalog {
        Ok(catalog) => catalog,
        Err(error) => {
            return row(DoctorStatus::Fail, "unreadable".into()).with_hint(format!("{error:#}"));
        }
    };
    let problems = catalog.problems();
    if problems.is_empty() {
        return match catalog.files.len() {
            0 => row(DoctorStatus::Info, "none".into()),
            files => row(
                DoctorStatus::Ok,
                format!("{files} file{}", plural_suffix(files)),
            ),
        };
    }
    let stops_selected = problems
        .iter()
        .any(|problem| problem.names() == Some(selected));
    let status = if stops_selected {
        DoctorStatus::Fail
    } else {
        DoctorStatus::Warn
    };
    let hints: Vec<_> = problems.iter().map(ToString::to_string).collect();
    row(
        status,
        format!("{} problem{}", hints.len(), plural_suffix(hints.len())),
    )
    .with_hint(hints.join("; "))
}

pub(super) fn clipboard_checks(clipboard: &ClipboardDoctorReport) -> Vec<DoctorCheck> {
    let text_status = if clipboard.text_write_healthy {
        DoctorStatus::Ok
    } else {
        DoctorStatus::Warn
    };
    let image_status = if clipboard.image_healthy() {
        DoctorStatus::Ok
    } else {
        DoctorStatus::Warn
    };
    vec![
        DoctorCheck::new(
            DoctorCheckId::ClipboardText,
            "Clipboard text write",
            text_status,
            clipboard.text_write_status,
        )
        .with_hint(format!(
            "{} session; {}",
            clipboard.session_label, clipboard.text_write_detail
        )),
        DoctorCheck::new(
            DoctorCheckId::ClipboardImage,
            "Clipboard image helper",
            image_status,
            clipboard.image_status(),
        )
        .with_hint(clipboard.image_detail()),
    ]
}

pub(super) fn rtk_check(available: bool) -> DoctorCheck {
    if available {
        DoctorCheck::new(DoctorCheckId::Rtk, RTK_LABEL, DoctorStatus::Ok, "available")
    } else {
        DoctorCheck::new(
            DoctorCheckId::Rtk,
            RTK_LABEL,
            DoctorStatus::Info,
            "unavailable",
        )
        .with_hint("optional shell-command rewriting helper")
    }
}

pub(super) fn rtk_disabled_check() -> DoctorCheck {
    DoctorCheck::new(
        DoctorCheckId::Rtk,
        RTK_LABEL,
        DoctorStatus::Info,
        "disabled",
    )
    .with_hint("set [behavior].rtk = true to rewrite shell commands")
}

/// Herdr socket state as seen from this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HerdrProbe {
    NotConfigured,
    Reachable,
    Unreachable,
    /// Configured, but reachability could not be determined.
    Unknown,
}

impl HerdrProbe {
    pub(crate) fn from_reporter(reporter: &HerdrReporter) -> Self {
        match (reporter.is_enabled(), reporter.socket_is_reachable()) {
            (false, _) => Self::NotConfigured,
            (true, Some(true)) => Self::Reachable,
            (true, Some(false)) => Self::Unreachable,
            (true, None) => Self::Unknown,
        }
    }
}

pub(super) fn herdr_check(probe: HerdrProbe) -> DoctorCheck {
    let id = DoctorCheckId::Herdr;
    match probe {
        HerdrProbe::NotConfigured => {
            DoctorCheck::new(id, "Herdr", DoctorStatus::Info, "not configured")
                .with_hint("Rho is not running inside Herdr")
        }
        HerdrProbe::Reachable => DoctorCheck::new(id, "Herdr", DoctorStatus::Ok, "connected"),
        HerdrProbe::Unreachable => DoctorCheck::new(id, "Herdr", DoctorStatus::Fail, "unreachable")
            .with_hint(
                "Herdr environment variables are set, but the socket did not accept a connection",
            ),
        HerdrProbe::Unknown => DoctorCheck::new(id, "Herdr", DoctorStatus::Warn, "unknown")
            .with_hint("Herdr is configured, but socket reachability could not be determined"),
    }
}

/// The MCP row: `checking` until a daemon session's servers arrive.
pub(crate) fn mcp_check(mcp: &DoctorMcp) -> DoctorCheck {
    let id = DoctorCheckId::Mcp;
    let label = "MCP";
    match mcp {
        DoctorMcp::Summary(summary) => mcp_summary_check(summary),
        DoctorMcp::Reading => DoctorCheck::new(id, label, DoctorStatus::Checking, "checking"),
        DoctorMcp::Unreadable(error) => {
            DoctorCheck::new(id, label, DoctorStatus::Warn, "unknown").with_hint(error.as_str())
        }
    }
}

fn mcp_summary_check(summary: &McpSessionSummary) -> DoctorCheck {
    let id = DoctorCheckId::Mcp;
    let label = "MCP";
    if !summary.configured {
        return DoctorCheck::new(id, label, DoctorStatus::Info, "not configured")
            .with_hint("no MCP servers under [mcp.servers]");
    }
    match summary.mode {
        McpLoadMode::Native if summary.connecting > 0 && summary.problems == 0 => {
            DoctorCheck::new(id, label, DoctorStatus::Info, "connecting").with_hint(format!(
                "{} connecting, {} connected, {} exported tool{}",
                summary.connecting,
                summary.connected,
                summary.exported_tools,
                plural_suffix(summary.exported_tools),
            ))
        }
        McpLoadMode::Native if summary.problems == 0 => {
            let (status, word) = if summary.connected > 0 {
                (DoctorStatus::Ok, "connected")
            } else {
                (DoctorStatus::Info, "idle")
            };
            DoctorCheck::new(id, label, status, word).with_hint(format!(
                "{} connected server{}, {} exported tool{}",
                summary.connected,
                plural_suffix(summary.connected),
                summary.exported_tools,
                plural_suffix(summary.exported_tools),
            ))
        }
        McpLoadMode::Native => DoctorCheck::new(id, label, DoctorStatus::Warn, "degraded")
            .with_hint(format!(
                "{} server problem{}, {} connected, {} tool{}; run /mcp for details",
                summary.problems,
                plural_suffix(summary.problems),
                summary.connected,
                summary.exported_tools,
                plural_suffix(summary.exported_tools),
            )),
        McpLoadMode::UnsupportedAgent => {
            let status = if summary.enabled == 0 && summary.problems == 0 {
                DoctorStatus::Info
            } else {
                DoctorStatus::Warn
            };
            DoctorCheck::new(id, label, status, "unsupported agent").with_hint(
                "native MCP loads only for Rho agents; the active agent does not host MCP tools",
            )
        }
        McpLoadMode::ToolsDisabled => {
            DoctorCheck::new(id, label, DoctorStatus::Info, "tools disabled")
                .with_hint("this session started with tools disabled, so MCP was not connected")
        }
    }
}

pub(super) fn plugins_check(report: &PluginLoadReport) -> DoctorCheck {
    let summary = report.summary();
    let id = DoctorCheckId::Plugins;
    let label = "Agent Plugins";
    if !summary.discovered {
        return DoctorCheck::new(id, label, DoctorStatus::Info, "none discovered").with_hint(
            format!(
                "no Agent Plugins found in the explicit roots; supported: {}",
                rho_sessions::plugins::SUPPORTED_COMPONENTS
            ),
        );
    }
    let status = if summary.rejected == 0 && summary.problems == 0 {
        DoctorStatus::Ok
    } else {
        DoctorStatus::Warn
    };
    let mut hint = format!(
        "{} skill{}, {} MCP server{}, {} agent file{}; supported: {}",
        summary.skills,
        plural_suffix(summary.skills),
        summary.mcp_servers,
        plural_suffix(summary.mcp_servers),
        summary.agent_files,
        plural_suffix(summary.agent_files),
        rho_sessions::plugins::SUPPORTED_COMPONENTS
    );
    if summary.untrusted > 0 {
        hint.push_str(&format!(
            "; set {} to activate project plugins",
            rho_sessions::plugins::TRUST_PROJECT_PLUGINS_ENV
        ));
    }
    DoctorCheck::new(id, label, status, plugins_summary(&summary)).with_hint(hint)
}

fn plugins_summary(summary: &PluginLoadSummary) -> String {
    let mut parts = vec![format!("{} loaded", summary.loaded)];
    if summary.disabled > 0 {
        parts.push(format!("{} disabled", summary.disabled));
    }
    if summary.untrusted > 0 {
        parts.push(format!("{} untrusted", summary.untrusted));
    }
    if summary.rejected > 0 {
        parts.push(format!("{} rejected", summary.rejected));
    }
    if summary.problems > 0 {
        parts.push(format!(
            "{} problem{}",
            summary.problems,
            plural_suffix(summary.problems)
        ));
    }
    parts.join(", ")
}

fn probe_writable(path: &Path, kind: PathKind) -> bool {
    if path.exists() {
        return match kind {
            PathKind::File if path.is_file() => {
                fs::OpenOptions::new().write(true).open(path).is_ok()
            }
            PathKind::Directory if path.is_dir() => probe_directory(path),
            PathKind::File | PathKind::Directory => false,
        };
    }
    let directory = match kind {
        PathKind::File => path.parent().unwrap_or(path),
        PathKind::Directory => path,
    };
    if fs::create_dir_all(directory).is_err() {
        return false;
    }
    probe_directory(directory)
}

fn probe_directory(directory: &Path) -> bool {
    let probe = directory.join(format!(".rho-doctor-{}", uuid::Uuid::new_v4()));
    let result = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    let _ = fs::remove_file(probe);
    result
}

#[cfg(test)]
#[path = "checks_tests.rs"]
mod tests;
