//! Discovery, trust, and ordering of hook definitions.

use std::path::{Path, PathBuf};

use crate::tools::canonical_tool_names;
use rho_sdk::hooks::HookEventKind;

use super::{
    config::{
        parse_hooks_file, ConfiguredHookEvent, HookConfigError, HookDefinition, ParsedHooks,
        WorkflowHookEventKind,
    },
    matcher::ToolMatcher,
    saved::{SavedHooks, SavedPart},
    HookSource,
};

pub use crate::workspace::{ProjectTrust, TRUST_PROJECT_HOOKS_ENV};

/// Why a project hooks file was skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedProjectHooks {
    pub path: PathBuf,
    definitions: Vec<HookDefinition>,
    error: Option<HookConfigError>,
}

impl SkippedProjectHooks {
    pub fn error(&self) -> Option<&HookConfigError> {
        self.error.as_ref()
    }
}

/// Loaded hooks plus what discovery decided along the way.
///
/// Only `hooks` run: a hook its file turns off (`enabled = false`) is kept
/// apart in `off`, for reports, so nothing that dispatches can run it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookCatalog {
    hooks: Vec<HookDefinition>,
    off: Vec<HookDefinition>,
    files: Vec<PathBuf>,
    skipped_untrusted: Option<SkippedProjectHooks>,
    blocking_only: bool,
    /// What is wrong with the files that load, in load order.
    problems: Vec<HookConfigError>,
}

impl HookCatalog {
    /// Loads user hooks, then project hooks when the workspace is trusted.
    ///
    /// User hooks are always eligible because they are the user's own files.
    /// What is wrong in one file, or in one entry, costs no other: it is kept
    /// in [`Self::problems`], for the host to tell.
    pub fn discover(
        rho_home: Option<&Path>,
        project_root: Option<&Path>,
        trust: ProjectTrust,
    ) -> Self {
        let mut catalog = Self::default();
        if let Some(home) = rho_home {
            catalog.add(HooksFileRead::user(home));
        }
        if let Some(root) = project_root {
            catalog.add(HooksFileRead::project(root, trust));
        }
        catalog
    }

    fn add(&mut self, file: HooksFileRead) {
        match file.outcome {
            HooksFileOutcome::Absent => {}
            HooksFileOutcome::Loaded(ParsedHooks { hooks, wrong }) => {
                self.files.push(file.path);
                let (on, off): (Vec<_>, Vec<_>) = hooks.into_iter().partition(|hook| hook.enabled);
                self.hooks.extend(on);
                self.off.extend(off);
                self.problems.extend(wrong);
            }
            HooksFileOutcome::Untrusted { definitions, error } => {
                self.skipped_untrusted = Some(SkippedProjectHooks {
                    path: file.path,
                    definitions,
                    error,
                });
            }
            HooksFileOutcome::Invalid(error) => self.problems.push(error),
        }
    }

    /// These hooks with each of `saves` over them, oldest first.
    pub(super) fn with_all_saved(&self, saves: &[SavedHooks]) -> Self {
        let over = |hooks: Self, saved: &SavedHooks| hooks.with_saved(saved);
        saves.iter().fold(self.clone(), over)
    }

    /// These hooks with what was `saved` of one file in place of the same
    /// hooks here, in the file's order. Every other hook stays as it is here,
    /// wherever the file has it by now.
    pub(super) fn with_saved(&self, saved: &SavedHooks) -> Self {
        let here = |hook: &HookDefinition| hook.source == saved.source;
        let kept: Vec<&HookDefinition> = (self.hooks.iter().chain(&self.off))
            .filter(|hook| here(hook) && !saved.holds(&hook.id))
            .collect();
        let mut of_file: Vec<HookDefinition> = (saved.file.hooks.iter())
            .filter_map(|hook| match saved.holds(&hook.id) {
                true => Some(hook.clone()),
                false => kept.iter().find(|it| it.id == hook.id).copied().cloned(),
            })
            .collect();
        for hook in kept {
            if !of_file.contains(hook) {
                of_file.push(hook.clone());
            }
        }
        let other = |hooks: &[HookDefinition]| -> Vec<HookDefinition> {
            hooks.iter().filter(|hook| !here(hook)).cloned().collect()
        };
        let mut next = Self {
            hooks: other(&self.hooks),
            off: other(&self.off),
            ..self.clone()
        };
        let (on, off): (Vec<_>, Vec<_>) = of_file.into_iter().partition(|hook| hook.enabled);
        next.hooks.extend(on);
        next.off.extend(off);
        // The user's hooks run before the project's.
        next.hooks.sort_by_key(|hook| hook.source);
        next.off.sort_by_key(|hook| hook.source);
        if !next.files.contains(&saved.path) {
            next.files.push(saved.path.clone());
        }
        match &saved.part {
            SavedPart::Whole => {
                next.problems.retain(|problem| problem.path != saved.path);
                next.problems.extend(saved.file.wrong.iter().cloned());
            }
            SavedPart::Hooks(ids) => next.problems.retain(|problem| {
                let fixed = problem.hook_id.as_ref().is_some_and(|id| ids.contains(id));
                problem.path != saved.path || !fixed
            }),
        }
        if self.blocking_only {
            next.retain_blocking();
        }
        next
    }

    /// What is wrong with the files that load: a file that cannot be read,
    /// or an entry that is skipped.
    pub fn problems(&self) -> &[HookConfigError] {
        &self.problems
    }

    /// The first problem that may cost the session a blocking hook.
    pub fn may_miss_a_block(&self) -> Option<&HookConfigError> {
        self.problems.iter().find(|problem| problem.may_block())
    }

    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.hooks.len()
    }

    /// Drops the observational hooks, for a session only the blocking
    /// gate hears of.
    pub(crate) fn retain_blocking(&mut self) {
        self.hooks.retain(|hook| hook.event().is_blocking());
        self.off.retain(|hook| hook.event().is_blocking());
        self.problems.retain(HookConfigError::may_block);
        self.blocking_only = true;
    }

    /// Whether [`Self::retain_blocking`] dropped the observational hooks.
    pub(super) fn is_blocking_only(&self) -> bool {
        self.blocking_only
    }

    /// Whether any blocking `before_tool_use` hook is configured.
    pub fn has_blocking_hooks(&self) -> bool {
        self.hooks.iter().any(|hook| hook.event().is_blocking())
    }

    /// Whether any observational hook is configured.
    pub fn has_observational_hooks(&self) -> bool {
        self.hooks.iter().any(|hook| !hook.event().is_blocking())
    }

    /// Whether any observational hook is configured that a session runs.
    pub(super) fn has_session_observers(&self) -> bool {
        self.hooks
            .iter()
            .any(|hook| !hook.event().is_blocking() && hook.event().runs_in_a_session())
    }

    #[cfg(test)]
    pub fn hooks(&self) -> &[HookDefinition] {
        &self.hooks
    }

    /// Files that were read, for reload and diagnostics.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// The project file that exists but was ignored for lack of trust.
    pub fn skipped_untrusted(&self) -> Option<&SkippedProjectHooks> {
        self.skipped_untrusted.as_ref()
    }

    /// Hooks for `event` that also match `tool`, in configured order.
    ///
    /// Order is user file first, then project file, each in file order. That is
    /// the order blocking hooks run in, and first denial wins.
    pub fn matching(&self, event: HookEventKind, tool: Option<&str>) -> Vec<&HookDefinition> {
        self.matching_configured(ConfiguredHookEvent::Sdk(event), tool)
    }

    pub(crate) fn matching_workflow(&self, event: WorkflowHookEventKind) -> Vec<&HookDefinition> {
        self.matching_configured(ConfiguredHookEvent::Workflow(event), None)
    }

    pub(crate) fn matching_configured(
        &self,
        event: ConfiguredHookEvent,
        tool: Option<&str>,
    ) -> Vec<&HookDefinition> {
        self.hooks
            .iter()
            .filter(|hook| hook.event() == event)
            .filter(|hook| match tool {
                Some(name) => hook.tools().matches(name),
                None => true,
            })
            .collect()
    }

    /// Human-readable spawn contract shown before trusted hooks run.
    ///
    /// Everything that decides what actually executes is listed: the resolved
    /// argv, working directory, timeout, and the exact environment the child
    /// receives. Trust is meaningless if the user cannot see this first.
    ///
    /// The hooks that run come first, in the order they run, then those their
    /// files turn off, then those of the skipped untrusted file, each with
    /// whether a session that loaded this catalog runs it.
    pub fn spawn_contract(&self) -> Vec<(HookState, HookSpawnContract)> {
        self.hooks
            .iter()
            .map(|hook| (HookState::Runs, hook))
            .chain(self.off.iter().map(|hook| (HookState::Off, hook)))
            .chain(
                self.skipped_untrusted
                    .iter()
                    .flat_map(|skipped| skipped.definitions.iter())
                    .map(|hook| (HookState::Untrusted, hook)),
            )
            .map(|(state, hook)| (state, spawn_contract(hook)))
            .collect()
    }
}

/// One hooks file, read as a session reads it under its project trust: what
/// [`HookCatalog::discover`] loads and `rho/hooks/list` (`configured.rs`)
/// lists, so the two cannot disagree on a file.
pub(super) struct HooksFileRead {
    pub(super) path: PathBuf,
    pub(super) outcome: HooksFileOutcome,
}

/// What reading one hooks file found.
pub(super) enum HooksFileOutcome {
    /// No file is there.
    Absent,
    /// A session loads its hooks, but for the wrong entries.
    Loaded(ParsedHooks),
    /// The project's file, skipped for lack of trust: its hooks, and why it
    /// could not be read or parsed, or else its first wrong entry.
    Untrusted {
        definitions: Vec<HookDefinition>,
        error: Option<HookConfigError>,
    },
    /// A file a session would load could not be read or parsed, so none of
    /// its hooks load.
    Invalid(HookConfigError),
}

impl HooksFileRead {
    /// The user's `hooks.toml` under `rho_home`, which needs no trust.
    pub(super) fn user(rho_home: &Path) -> Self {
        Self::read(
            user_hooks_path(rho_home),
            HookSource::User,
            None,
            ProjectTrust::Trusted,
        )
    }

    /// The `.rho/hooks.toml` of the project at `root`, loaded under `trust`.
    pub(super) fn project(root: &Path, trust: ProjectTrust) -> Self {
        Self::read(
            project_hooks_path(root),
            HookSource::Project,
            Some(root),
            trust,
        )
    }

    fn read(
        path: PathBuf,
        source: HookSource,
        project_root: Option<&Path>,
        trust: ProjectTrust,
    ) -> Self {
        let outcome = match (
            read_definitions(&path, source, project_root),
            trust.is_trusted(),
        ) {
            (Ok(None), _) => HooksFileOutcome::Absent,
            (Ok(Some(hooks)), true) => HooksFileOutcome::Loaded(hooks),
            (Ok(Some(ParsedHooks { hooks, wrong })), false) => HooksFileOutcome::Untrusted {
                definitions: hooks,
                error: wrong.into_iter().next(),
            },
            (Err(error), true) => HooksFileOutcome::Invalid(error),
            (Err(error), false) => HooksFileOutcome::Untrusted {
                definitions: Vec::new(),
                error: Some(error),
            },
        };
        Self { path, outcome }
    }
}

/// Whether a session that loaded a catalog runs one hook it lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookState {
    /// It runs on its event.
    Runs,
    /// Its file sets `enabled = false`.
    Off,
    /// It belongs to the project's file, which the session does not trust.
    Untrusted,
}

/// What one hook will execute, shown to the user before trust is granted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookSpawnContract {
    pub id: String,
    pub(crate) event: ConfiguredHookEvent,
    pub tools: ToolMatcher,
    pub command: Vec<String>,
    pub working_directory: PathBuf,
    pub timeout: std::time::Duration,
    pub environment: Vec<String>,
    /// Edit tools `tools` misses while it names others: a load-time
    /// problem that does not stop the hook from running.
    pub missing_edit_tools: Vec<&'static str>,
}

/// The user's hooks file of the Rho home `rho_home`.
pub fn user_hooks_path(rho_home: &Path) -> PathBuf {
    rho_home.join("hooks.toml")
}

/// The hooks file of the project at `root`.
pub fn project_hooks_path(root: &Path) -> PathBuf {
    root.join(".rho").join("hooks.toml")
}

fn read_definitions(
    path: &Path,
    source: HookSource,
    project_root: Option<&Path>,
) -> Result<Option<ParsedHooks>, HookConfigError> {
    let contents = match rho_atomic_file::read_replaceable(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(HookConfigError::at_file(
                path,
                format!("cannot read hooks file: {error}"),
            ));
        }
    };
    parse_hooks_file(
        path,
        &contents,
        source,
        project_root,
        canonical_tool_names(),
    )
    .map(Some)
}

pub(super) fn spawn_contract(hook: &HookDefinition) -> HookSpawnContract {
    HookSpawnContract {
        id: hook.qualified_id(),
        event: hook.event(),
        tools: hook.tools().clone(),
        command: hook.command().to_vec(),
        working_directory: hook.working_directory().to_path_buf(),
        timeout: hook.timeout(),
        // The names `build_command` gives the child: the base set, where the
        // daemon listens, Rho's own marker, and the hook's allowlist.
        environment: rho_host_process::child_env::base_names()
            .chain([
                rho_host_process::child_env::DAEMON_RUNTIME_ENV,
                super::IN_HOOK_ENV,
            ])
            .map(str::to_owned)
            .chain(hook.env().iter().cloned())
            .collect(),
        missing_edit_tools: hook.tools().missing_edit_tools(),
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
