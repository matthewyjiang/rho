//! Serializable views of the hook configuration and recent hook activity:
//! [`HookReport`] for diagnostics and the `/hooks` overlay, and the typed
//! report a daemon session answers, both read from one [`HookSnapshot`].
//!
//! A daemon session's report reads its hooks files again and checks them
//! against the hooks the session runs ([`HookSnapshot::checked`]); it never
//! installs what it read. The `rho` tool's report is the running hooks alone.
//!
//! Kept next to the hook types rather than in the diagnostics module so the
//! hook contract stays explicit. Diagnostics and the `/hooks` overlay consume
//! that data; they do not decide which programs run.

use std::{path::PathBuf, sync::Arc};

use rho_protocol::{
    HookActivityRecord, HookContract, HookStatus, HookTools, HookWarning, InvalidHooksFile,
    SessionHooksReport, SkippedHooksFile,
};
use rho_sdk::hooks::HookEventKind;
use serde::{Deserialize, Serialize};

use super::{
    activity::{HookActivity, HookOutcome},
    catalog::{HookCatalog, HookSpawnContract, HookState},
    config::{ConfiguredHookEvent, HookConfigError, WorkflowHookEventKind},
    dispatch::HookEngine,
    HookPipeline, HookPorts,
};

/// What a hook will execute, ready to show before trust is granted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookContractView {
    /// Whether the session runs it, and how it differs from its file.
    pub status: HookListedStatus,
    pub id: String,
    pub event: String,
    pub tools: String,
    pub command: Vec<String>,
    pub working_directory: String,
    pub timeout: String,
    pub environment: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Whether a session runs a hook a report lists, as [`HookStatus`] tells
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookListedStatus {
    /// The session runs it as its file defines it.
    Active,
    /// It belongs to the project's file, which the session does not trust.
    Untrusted,
    /// Its file sets `enabled = false`, so it does not run.
    Off,
    /// Its file defines it, but the session does not run it yet.
    Pending,
    /// Its file defines it, but the session started without a hook of its
    /// kind, so it runs only once the session is opened again.
    NeedsReopen,
    /// The session still runs it, but its file no longer defines it so.
    Stale,
}

/// One recorded hook invocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookActivityView {
    pub hook: String,
    pub event: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HookActivityView {
    /// Why the invocation failed; `None` for any other outcome.
    pub fn failure(&self) -> Option<&str> {
        (self.outcome == HookOutcome::FAILED).then(|| self.detail.as_deref().unwrap_or_default())
    }
}

impl From<&HookActivity> for HookActivityView {
    fn from(activity: &HookActivity) -> Self {
        Self {
            hook: activity.hook_label().to_owned(),
            event: activity.event.wire_name().to_owned(),
            outcome: activity.outcome.label().to_owned(),
            duration_ms: activity
                .duration
                .map(|duration| duration.as_millis() as u64),
            truncated: activity.truncated,
            detail: activity.outcome.detail().map(str::to_owned),
        }
    }
}

/// Everything `rho(action="hooks")` reports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookReport {
    pub enabled: bool,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_untrusted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_untrusted_error: Option<String>,
    /// A hooks file a reload would refuse; the session keeps the hooks
    /// listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<InvalidHooksFileView>,
    /// What the session, or one it started, runs without.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<MissingHookView>,
    pub hooks: Vec<HookContractView>,
    pub recent_activity: Vec<HookActivityView>,
}

/// A hooks file that does not load, as [`HookReport`] shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidHooksFileView {
    pub path: String,
    /// What is wrong, without the path.
    pub error: String,
}

/// A hook that does not run because its file is wrong, as [`HookReport`]
/// shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingHookView {
    pub path: String,
    /// What is wrong and with which entry, without the path.
    pub error: String,
    /// Whether it blocks tools, or may.
    pub may_block: bool,
}

impl MissingHookView {
    /// What the session runs without, in one line for the person.
    pub(crate) fn warning(&self) -> String {
        let Self {
            path,
            error,
            may_block,
        } = self;
        match may_block {
            true => format!("a hook that can block tools may not run: {path}: {error}"),
            false => format!("a hook does not run: {path}: {error}"),
        }
    }
}

impl From<&rho_protocol::MissingHook> for MissingHookView {
    fn from(hook: &rho_protocol::MissingHook) -> Self {
        Self {
            path: rho_other_agents::paths::display(&hook.path),
            error: hook.error.clone(),
            may_block: hook.may_block,
        }
    }
}

/// What a session's hooks are and did, read at one moment: the source of
/// both [`HookReport`] and the typed report a daemon session answers
/// (`SessionReport::Hooks`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookSnapshot {
    enabled: bool,
    files: Vec<PathBuf>,
    skipped_untrusted: Option<SkippedHooksFile>,
    invalid: Option<InvalidHooksFile>,
    missing: Vec<HookConfigError>,
    hooks: Vec<ListedHook>,
    activity: Vec<HookActivity>,
}

/// One hook a report lists, and whether its session runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ListedHook {
    contract: HookSpawnContract,
    status: HookListedStatus,
}

impl HookSnapshot {
    /// A session with no hook runtime.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            files: Vec::new(),
            skipped_untrusted: None,
            invalid: None,
            missing: Vec::new(),
            hooks: Vec::new(),
            activity: Vec::new(),
        }
    }

    /// The hooks files as read now (`files`), checked against the hooks a
    /// session running `running` runs; `None` for a session without a hook
    /// runtime.
    ///
    /// A hook the files define is active when the session runs it exactly
    /// so, or when the daemon runs it rather than a session. Otherwise it is
    /// pending when a reload would load it, and needs a reopen when the files
    /// define a kind of hook the session started without (see [`HookPorts`]),
    /// which refuses the whole reload. One the session runs that the files no
    /// longer define is stale, which is how a hook its file has since turned
    /// off reads, beside the file's `off` hook, until a reload. Files that may miss a blocking hook, which a
    /// reload refuses, are reported as `invalid` with the hooks the session
    /// runs. `missing` is what the session runs without. A session that runs
    /// the blocking hooks alone is not told of the others.
    pub(super) fn checked(
        running: Option<&HookPipeline>,
        files: HookCatalog,
        missing: Vec<HookConfigError>,
    ) -> Self {
        let files = match running {
            Some(hooks) => hooks.for_session(files),
            None => files,
        };
        let ports = HookPorts::of(running);
        let current = running.map(|hooks| hooks.engine().catalog());
        let activity = running.map_or_else(Vec::new, |hooks| hooks.engine().activity());
        if let Some(error) = files.may_miss_a_block() {
            return Self {
                enabled: running.is_some(),
                invalid: Some(InvalidHooksFile {
                    path: error.path.clone(),
                    error: error.detail(),
                }),
                missing,
                activity,
                ..current
                    .as_deref()
                    .map_or_else(Self::disabled, Self::running)
            };
        }
        let runs: Vec<HookSpawnContract> = current
            .map(|catalog| that_run(&catalog.spawn_contract()))
            .unwrap_or_default();
        let reloadable = ports.missing(&files).is_none();
        let defined = files.spawn_contract();
        // Stale unless the files would run it the same, so a hook turned
        // off or untrusted since is stale beside its new listing.
        let would_run = that_run(&defined);
        let stale: Vec<ListedHook> = runs
            .iter()
            .filter(|contract| contract.event.runs_in_a_session() && !would_run.contains(contract))
            .map(|contract| ListedHook {
                contract: contract.clone(),
                status: HookListedStatus::Stale,
            })
            .collect();
        let hooks = defined
            .into_iter()
            .map(|(state, contract)| {
                let status = match state {
                    HookState::Untrusted => HookListedStatus::Untrusted,
                    HookState::Off => HookListedStatus::Off,
                    HookState::Runs if !contract.event.runs_in_a_session() => {
                        HookListedStatus::Active
                    }
                    HookState::Runs if runs.contains(&contract) => HookListedStatus::Active,
                    HookState::Runs if reloadable => HookListedStatus::Pending,
                    HookState::Runs => HookListedStatus::NeedsReopen,
                };
                ListedHook { contract, status }
            })
            .chain(stale)
            .collect();
        Self {
            enabled: running.is_some(),
            files: files.files().to_vec(),
            skipped_untrusted: skipped_untrusted(&files),
            invalid: None,
            missing,
            hooks,
            activity,
        }
    }

    /// The hooks `catalog` runs, with no activity.
    fn running(catalog: &HookCatalog) -> Self {
        Self {
            enabled: true,
            files: catalog.files().to_vec(),
            skipped_untrusted: skipped_untrusted(catalog),
            invalid: None,
            missing: Vec::new(),
            hooks: catalog
                .spawn_contract()
                .into_iter()
                .map(|(state, contract)| ListedHook {
                    status: match state {
                        HookState::Runs => HookListedStatus::Active,
                        HookState::Off => HookListedStatus::Off,
                        HookState::Untrusted => HookListedStatus::Untrusted,
                    },
                    contract,
                })
                .collect(),
            activity: Vec::new(),
        }
    }

    /// The serializable view `rho(action="hooks")` and the `/hooks` overlay
    /// show.
    pub fn report(&self) -> HookReport {
        HookReport {
            enabled: self.enabled,
            files: self
                .files
                .iter()
                .map(|path| rho_other_agents::paths::display(path))
                .collect(),
            skipped_untrusted: self
                .skipped_untrusted
                .as_ref()
                .map(|skipped| rho_other_agents::paths::display(&skipped.path)),
            skipped_untrusted_error: self
                .skipped_untrusted
                .as_ref()
                .and_then(|skipped| skipped.error.clone()),
            invalid: self.invalid.as_ref().map(|invalid| InvalidHooksFileView {
                path: rho_other_agents::paths::display(&invalid.path),
                error: invalid.error.clone(),
            }),
            missing: self
                .missing
                .iter()
                .map(|problem| MissingHookView::from(&missing_hook(problem)))
                .collect(),
            hooks: self.hooks.iter().map(contract_view).collect(),
            recent_activity: self.activity.iter().map(HookActivityView::from).collect(),
        }
    }

    /// The typed report a daemon session answers.
    pub fn session_report(&self) -> SessionHooksReport {
        SessionHooksReport {
            enabled: self.enabled,
            files: self.files.clone(),
            skipped_untrusted: self.skipped_untrusted.clone(),
            invalid: self.invalid.clone(),
            missing: self.missing.iter().map(missing_hook).collect(),
            hooks: self.hooks.iter().map(listed_contract).collect(),
            recent_activity: self.activity.iter().map(activity_record).collect(),
        }
    }
}

/// The contracts of `listed` that a session runs.
fn that_run(listed: &[(HookState, HookSpawnContract)]) -> Vec<HookSpawnContract> {
    listed
        .iter()
        .filter(|(state, _)| *state == HookState::Runs)
        .map(|(_, contract)| contract.clone())
        .collect()
}

fn skipped_untrusted(catalog: &HookCatalog) -> Option<SkippedHooksFile> {
    catalog.skipped_untrusted().map(|skipped| SkippedHooksFile {
        path: skipped.path.clone(),
        error: skipped.error().map(HookConfigError::detail),
    })
}

/// Live hook state a diagnostics surface can read at any time.
#[derive(Clone)]
pub struct HookInspector {
    engine: Arc<HookEngine>,
}

impl HookInspector {
    pub fn new(runtime: &HookPipeline) -> Self {
        Self {
            engine: Arc::clone(runtime.engine()),
        }
    }

    /// The hooks the session runs and what they did.
    pub fn snapshot(&self) -> HookSnapshot {
        HookSnapshot {
            activity: self.engine.activity(),
            missing: self.engine.environment().watch().missing(),
            ..HookSnapshot::running(&self.engine.catalog())
        }
    }

    pub fn report(&self) -> HookReport {
        self.snapshot().report()
    }
}

impl std::fmt::Debug for HookInspector {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HookInspector")
            .field("hooks", &self.engine.catalog().len())
            .finish()
    }
}

/// Renders one listed hook's resolved spawn contract.
fn contract_view(hook: &ListedHook) -> HookContractView {
    let contract = &hook.contract;
    HookContractView {
        status: hook.status,
        id: contract.id.clone(),
        event: contract.event.wire_name().to_owned(),
        tools: contract.tools.describe(),
        command: contract.command.clone(),
        working_directory: rho_other_agents::paths::display(&contract.working_directory),
        timeout: humantime::format_duration(contract.timeout).to_string(),
        environment: contract.environment.clone(),
        warning: (!contract.missing_edit_tools.is_empty()).then(|| {
            format!(
                "skips some edit tools; add {} so this hook runs for every edit format",
                contract.missing_edit_tools.join(", ")
            )
        }),
    }
}

/// A listed hook as the typed report carries it.
fn listed_contract(hook: &ListedHook) -> HookContract {
    let status = match hook.status {
        HookListedStatus::Active => HookStatus::Active,
        HookListedStatus::Untrusted => HookStatus::Untrusted,
        HookListedStatus::Off => HookStatus::Off,
        HookListedStatus::Pending => HookStatus::Pending,
        HookListedStatus::NeedsReopen => HookStatus::NeedsReopen,
        HookListedStatus::Stale => HookStatus::Stale,
    };
    contract(&hook.contract, status)
}

/// `contract` as the typed reports carry it, with `status`.
pub(super) fn contract(contract: &HookSpawnContract, status: HookStatus) -> HookContract {
    HookContract {
        id: contract.id.clone(),
        status,
        event: wire_event(contract.event),
        tools: contract
            .tools
            .patterns()
            .map_or(HookTools::All, |patterns| HookTools::Matching { patterns }),
        command: contract.command.clone(),
        working_directory: contract.working_directory.clone(),
        timeout_ms: u64::try_from(contract.timeout.as_millis()).unwrap_or(u64::MAX),
        environment: contract.environment.clone(),
        warnings: (!contract.missing_edit_tools.is_empty())
            .then(|| HookWarning::MissingEditTools {
                tools: contract
                    .missing_edit_tools
                    .iter()
                    .map(|tool| (*tool).to_owned())
                    .collect(),
            })
            .into_iter()
            .collect(),
    }
}

/// `problem` as the typed reports carry it.
pub(super) fn missing_hook(problem: &HookConfigError) -> rho_protocol::MissingHook {
    rho_protocol::MissingHook::new(
        problem.path.clone(),
        problem.hook_id.clone(),
        problem.detail(),
        problem.may_block(),
    )
}

fn activity_record(activity: &HookActivity) -> HookActivityRecord {
    HookActivityRecord {
        hook: activity.hook_id.clone(),
        event: wire_event(activity.event),
        outcome: match &activity.outcome {
            HookOutcome::Continued => rho_protocol::HookOutcome::Continued,
            HookOutcome::Denied { reason } => rho_protocol::HookOutcome::Denied {
                reason: reason.clone(),
            },
            HookOutcome::Observed => rho_protocol::HookOutcome::Observed,
            HookOutcome::Failed { reason } => rho_protocol::HookOutcome::Failed {
                reason: reason.clone(),
            },
            HookOutcome::Dropped => rho_protocol::HookOutcome::Dropped,
        },
        duration_ms: activity
            .duration
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)),
        output_truncated: activity.truncated,
    }
}

fn wire_event(event: ConfiguredHookEvent) -> rho_protocol::HookEvent {
    use rho_protocol::HookEvent as Wire;
    match event {
        ConfiguredHookEvent::Sdk(event) => match event {
            HookEventKind::SessionStarted => Wire::SessionStarted,
            HookEventKind::BeforeToolUse => Wire::BeforeToolUse,
            HookEventKind::AfterToolUse => Wire::AfterToolUse,
            HookEventKind::RunCompleted => Wire::RunCompleted,
            HookEventKind::RunFailed => Wire::RunFailed,
            HookEventKind::InputRequested => Wire::InputRequested,
            HookEventKind::SessionCompleted => Wire::SessionCompleted,
            HookEventKind::SessionFailed => Wire::SessionFailed,
            // An SDK event this rho does not name yet.
            _ => Wire::Unknown,
        },
        ConfiguredHookEvent::Workflow(event) => match event {
            WorkflowHookEventKind::Started => Wire::WorkflowStarted,
            WorkflowHookEventKind::NodeStarted => Wire::WorkflowNodeStarted,
            WorkflowHookEventKind::NodeFinished => Wire::WorkflowNodeFinished,
            WorkflowHookEventKind::Completed => Wire::WorkflowCompleted,
            WorkflowHookEventKind::Failed => Wire::WorkflowFailed,
            WorkflowHookEventKind::Cancelled => Wire::WorkflowCancelled,
        },
        ConfiguredHookEvent::TriggerHeld => Wire::TriggerHeld,
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
