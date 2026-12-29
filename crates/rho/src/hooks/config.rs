//! `hooks.toml` parsing and validation.
//!
//! Executable policy is deliberately kept out of `config.toml`: preferences and
//! "programs Rho will run" are different trust questions and belong in different
//! files. Unknown keys are rejected so a typo cannot silently disable a hook.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Deserialize;

use rho_sdk::hooks::HookEventKind;

use crate::toml_text::{self, Position};

use super::{
    matcher::{ToolMatcher, ToolMatcherError},
    HookSource,
};

/// App-owned events that use the hook runtime without extending the SDK model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkflowHookEventKind {
    Started,
    NodeStarted,
    NodeFinished,
    Completed,
    Failed,
    Cancelled,
}

impl WorkflowHookEventKind {
    pub(crate) const ALL: &'static [Self] = &[
        Self::Started,
        Self::NodeStarted,
        Self::NodeFinished,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
    ];

    pub(crate) const fn wire_name(self) -> &'static str {
        match self {
            Self::Started => "workflow_started",
            Self::NodeStarted => "workflow_node_started",
            Self::NodeFinished => "workflow_node_finished",
            Self::Completed => "workflow_completed",
            Self::Failed => "workflow_failed",
            Self::Cancelled => "workflow_cancelled",
        }
    }

    pub(crate) fn from_wire_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|event| event.wire_name() == name)
    }
}

/// Configured event vocabulary. Generic SDK events stay in the SDK; workflow
/// lifecycle events stay in the app that owns workflow policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConfiguredHookEvent {
    Sdk(HookEventKind),
    Workflow(WorkflowHookEventKind),
    /// Something keeps a trigger from running. Only the user's own hooks hear
    /// it: a trigger is no project's.
    TriggerHeld,
}

impl ConfiguredHookEvent {
    fn from_wire_name(name: &str) -> Option<Self> {
        HookEventKind::from_wire_name(name)
            .map(Self::Sdk)
            .or_else(|| WorkflowHookEventKind::from_wire_name(name).map(Self::Workflow))
            .or_else(|| (name == Self::TriggerHeld.wire_name()).then_some(Self::TriggerHeld))
    }

    pub(crate) const fn wire_name(self) -> &'static str {
        match self {
            Self::Sdk(event) => event.wire_name(),
            Self::Workflow(event) => event.wire_name(),
            Self::TriggerHeld => "trigger_held",
        }
    }

    pub(crate) const fn is_blocking(self) -> bool {
        match self {
            Self::Sdk(event) => event.is_blocking(),
            Self::Workflow(_) | Self::TriggerHeld => false,
        }
    }

    /// Whether a session runs its hooks. The daemon runs those of
    /// `trigger_held`, from the hooks file as it is then.
    pub(super) const fn runs_in_a_session(self) -> bool {
        match self {
            Self::Sdk(_) | Self::Workflow(_) => true,
            Self::TriggerHeld => false,
        }
    }

    const fn has_tool(self) -> bool {
        matches!(
            self,
            Self::Sdk(HookEventKind::BeforeToolUse | HookEventKind::AfterToolUse)
        )
    }
}

impl std::fmt::Display for ConfiguredHookEvent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.wire_name())
    }
}

/// The only schema version this build understands.
pub(crate) const HOOKS_SCHEMA_VERSION: u32 = 1;

/// Longest a single hook program may run before it is killed.
pub(crate) const MAX_HOOK_TIMEOUT: Duration = Duration::from_secs(600);

/// Raw file shape. Serde rejects unknown fields so a misspelled key fails
/// loudly. Each entry is read on its own ([`entry`]), so a wrong one costs no
/// other.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHooksFile {
    version: u32,
    #[serde(default)]
    hook: Vec<toml::Table>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHook {
    /// With its place, for an ID that cannot be shown.
    id: toml::Spanned<String>,
    on: String,
    #[serde(default)]
    tools: Option<Vec<toml::Spanned<String>>>,
    command: Vec<String>,
    timeout: String,
    #[serde(default)]
    env: Vec<String>,
    /// `false` keeps the hook in its file without running it. It is still
    /// validated, so turning it back on cannot surface a new error.
    #[serde(default = "enabled_by_default")]
    enabled: bool,
}

const fn enabled_by_default() -> bool {
    true
}

/// One validated hook, resolved against the file that declared it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookDefinition {
    pub(crate) source: HookSource,
    pub(crate) id: String,
    pub(crate) event: ConfiguredHookEvent,
    pub(crate) tools: ToolMatcher,
    /// Argv with the program resolved to an absolute path where determinable.
    pub(crate) command: Vec<String>,
    /// Native executable path retained separately from its diagnostic rendering.
    pub(crate) executable: PathBuf,
    pub(crate) timeout: Duration,
    pub(crate) env: Vec<String>,
    pub(crate) working_directory: PathBuf,
    /// Whether its file lets it run (`enabled`, true by default). A catalog
    /// keeps a hook that is off apart from those that run.
    pub(crate) enabled: bool,
}

impl HookDefinition {
    /// Namespaced identity used in diagnostics, denial reasons, and envelopes.
    ///
    /// Namespacing by source is what lets a project ship a hook whose id already
    /// exists in the user's file without either one breaking.
    pub fn qualified_id(&self) -> String {
        format!("{}:{}", self.source.label(), self.id)
    }

    pub(crate) fn event(&self) -> ConfiguredHookEvent {
        self.event
    }

    pub fn command(&self) -> &[String] {
        &self.command
    }

    pub(crate) fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn env(&self) -> &[String] {
        &self.env
    }

    pub fn working_directory(&self) -> &Path {
        &self.working_directory
    }

    pub fn tools(&self) -> &ToolMatcher {
        &self.tools
    }
}

/// What one hooks file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedHooks {
    pub(crate) hooks: Vec<HookDefinition>,
    /// The entries that are skipped, each with why, in file order.
    pub(crate) wrong: Vec<HookConfigError>,
}

/// What a wrong hooks file, or one wrong entry of it, may cost a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingHook {
    /// A hook that only hears of what happened.
    Observing,
    /// A blocking hook, or one nobody can tell from it: without it a tool
    /// call may go ahead that the person meant to stop.
    MayBlock,
}

/// A `hooks.toml`, or one entry of it, that could not be used.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{path}: {detail}", detail = self.detail())]
pub struct HookConfigError {
    pub path: PathBuf,
    pub(crate) missing: MissingHook,
    pub hook_id: Option<String>,
    pub field: Option<String>,
    pub message: String,
}

impl HookConfigError {
    fn new(
        path: &Path,
        hook_id: Option<&str>,
        field: Option<&str>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.to_path_buf(),
            missing: MissingHook::MayBlock,
            hook_id: hook_id.map(str::to_owned),
            field: field.map(str::to_owned),
            message: message.into(),
        }
    }

    /// Whether what it costs a session may be a blocking hook.
    pub fn may_block(&self) -> bool {
        self.missing == MissingHook::MayBlock
    }

    /// What is wrong, without the file's path, for a view that shows the
    /// path on its own.
    pub fn detail(&self) -> String {
        let message = &self.message;
        match (&self.hook_id, &self.field) {
            (Some(id), Some(field)) => format!("hook '{id}': field '{field}': {message}"),
            (Some(id), None) => format!("hook '{id}': {message}"),
            (None, Some(field)) => format!("field '{field}': {message}"),
            (None, None) => message.clone(),
        }
    }

    pub(crate) fn at_file(path: &Path, message: impl Into<String>) -> Self {
        Self::new(path, None, None, message)
    }

    fn at_field(path: &Path, field: &str, message: impl Into<String>) -> Self {
        Self::new(path, None, Some(field), message)
    }

    fn at_hook(path: &Path, id: &str, field: &str, message: impl Into<String>) -> Self {
        Self::new(path, Some(id), Some(field), message)
    }
}

/// Parses and validates one hooks file. A wrong entry is skipped and told in
/// [`ParsedHooks::wrong`]; the error is for a file no entry can be read from.
///
/// `project_root` is `Some` for a project file. Project commands must be given
/// in path form so granting trust to a workspace cannot silently bind whatever
/// `PATH` happens to resolve today.
pub fn parse_hooks_file(
    path: &Path,
    contents: &str,
    source: HookSource,
    project_root: Option<&Path>,
    canonical_tools: &[&str],
) -> Result<ParsedHooks, HookConfigError> {
    let mut parsed = ParsedHooks::default();
    for (_, read) in read_entries(path, contents, source, project_root, canonical_tools)? {
        match read {
            Ok(hook) => parsed.hooks.push(hook),
            Err(error) => parsed.wrong.push(error),
        }
    }
    Ok(parsed)
}

/// One `[[hook]]` as its file holds it, and the hook it is or why it is wrong.
pub(super) type ReadEntry = (toml::Table, Result<HookDefinition, HookConfigError>);

/// Every entry of one hooks file, in file order, as [`parse_hooks_file`]
/// reads them.
pub(super) fn read_entries(
    path: &Path,
    contents: &str,
    source: HookSource,
    project_root: Option<&Path>,
    canonical_tools: &[&str],
) -> Result<Vec<ReadEntry>, HookConfigError> {
    let raw: RawHooksFile = toml_text::from_str(contents)
        .map_err(|problem| HookConfigError::at_file(path, problem.to_string()))?;
    if raw.version != HOOKS_SCHEMA_VERSION {
        return Err(HookConfigError::at_field(
            path,
            "version",
            format!(
                "unsupported hooks schema version; this build understands {HOOKS_SCHEMA_VERSION}"
            ),
        ));
    }

    let document = toml_text::spanned(contents)
        .ok_or_else(|| HookConfigError::at_file(path, "the file could not be read"))?;
    let mut entries = Vec::new();
    let mut accepted = BTreeSet::new();
    for (index, table) in raw.hook.into_iter().enumerate() {
        let read = entry(path, contents, &document, index).and_then(|hook| {
            let id = hook.id.get_ref().trim();
            if accepted.contains(id) {
                return Err(HookConfigError::at_hook(
                    path,
                    id,
                    "id",
                    "duplicate hook ID in this file",
                ));
            }
            let hook = validate(path, contents, hook, source, project_root, canonical_tools)?;
            accepted.insert(hook.id.clone());
            Ok(hook)
        });
        let read = read.map_err(|error| HookConfigError {
            missing: missing_without(&table),
            ..error
        });
        entries.push((table, read));
    }
    Ok(entries)
}

/// The entry at `index` of `contents`, whose ID [`is_hook_id`] accepts.
fn entry(
    path: &Path,
    contents: &str,
    document: &toml_text::Spanned<'_>,
    index: usize,
) -> Result<RawHook, HookConfigError> {
    let unreadable = || HookConfigError::at_file(path, "a hook could not be read");
    let table = match document.get("hook") {
        Some(toml_edit::Item::ArrayOfTables(hooks)) => hooks.get(index).cloned(),
        Some(toml_edit::Item::Value(toml_edit::Value::Array(hooks))) => hooks
            .get(index)
            .and_then(toml_edit::Value::as_inline_table)
            .map(|hook| hook.clone().into_table()),
        Some(_) | None => None,
    }
    .ok_or_else(unreadable)?;
    let named = table
        .get("id")
        .and_then(toml_edit::Item::as_str)
        .map(str::trim)
        .filter(|id| is_hook_id(id))
        .map(str::to_owned);
    let hook: RawHook = toml_text::from_table(table, Some(contents)).map_err(|problem| {
        HookConfigError::new(path, named.as_deref(), None, problem.to_string())
    })?;
    if named.is_none() {
        // Without the ID, which is what is wrong and may be anything.
        let at = Position::at(contents, hook.id.span().start);
        return Err(HookConfigError::at_field(
            path,
            "id",
            at.mark("a hook ID is one or more ASCII letters, digits, '-', '_', and '.'"),
        ));
    }
    Ok(hook)
}

/// What a session misses without the wrong entry `table`. One its file turns
/// off would not have run.
fn missing_without(table: &toml::Table) -> MissingHook {
    let off = table.get("enabled").and_then(toml::Value::as_bool) == Some(false);
    let event = table
        .get("on")
        .and_then(toml::Value::as_str)
        .and_then(ConfiguredHookEvent::from_wire_name);
    match event {
        _ if off => MissingHook::Observing,
        Some(event) if !event.is_blocking() => MissingHook::Observing,
        Some(_) | None => MissingHook::MayBlock,
    }
}

fn is_hook_id(id: &str) -> bool {
    let allowed =
        |character: char| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.');
    !id.is_empty() && id.chars().all(allowed)
}

/// `raw`, whose ID [`is_hook_id`] accepts, as a hook. An error names the hook
/// and the field, never what the field holds.
fn validate(
    path: &Path,
    contents: &str,
    raw: RawHook,
    source: HookSource,
    project_root: Option<&Path>,
    canonical_tools: &[&str],
) -> Result<HookDefinition, HookConfigError> {
    let id = raw.id.get_ref().trim().to_owned();

    let event = ConfiguredHookEvent::from_wire_name(&raw.on).ok_or_else(|| {
        HookConfigError::at_hook(
            path,
            &id,
            "on",
            format!("unknown event; known events are {}", known_events()),
        )
    })?;

    if source == HookSource::Project && event == ConfiguredHookEvent::TriggerHeld {
        return Err(HookConfigError::at_hook(
            path,
            &id,
            "on",
            format!("'{event}' runs only hooks of your own hooks file, not of a project's"),
        ));
    }

    let tools = build_matcher(path, contents, &id, event, raw.tools, canonical_tools)?;
    let (executable, command) = resolve_command(path, &id, raw.command, source, project_root)?;
    let timeout = parse_timeout(path, &id, &raw.timeout)?;
    let env = validate_env(path, &id, raw.env)?;

    Ok(HookDefinition {
        source,
        id,
        event,
        tools,
        command,
        executable,
        timeout,
        env,
        working_directory: project_root
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.parent().unwrap_or(Path::new(".")).to_path_buf()),
        enabled: raw.enabled,
    })
}

fn build_matcher(
    path: &Path,
    contents: &str,
    id: &str,
    event: ConfiguredHookEvent,
    tools: Option<Vec<toml::Spanned<String>>>,
    canonical_tools: &[&str],
) -> Result<ToolMatcher, HookConfigError> {
    let Some(patterns) = tools else {
        return Ok(ToolMatcher::any());
    };
    if !event.has_tool() {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "tools",
            format!("event '{event}' has no tool to match"),
        ));
    }
    // Where `pattern` is, since an error does not show it.
    let place = |pattern: &str, reason: String| {
        let entry = patterns
            .iter()
            .find(|entry| entry.get_ref().trim() == pattern);
        toml_text::placed(
            entry.map(|entry| Position::at(contents, entry.span().start)),
            reason,
        )
    };
    let names = patterns
        .iter()
        .map(|entry| entry.get_ref().clone())
        .collect();
    ToolMatcher::new(names, canonical_tools).map_err(|error| match error {
        ToolMatcherError::Empty => {
            HookConfigError::at_hook(path, id, "tools", "tool list is empty")
        }
        ToolMatcherError::BlankPattern => {
            HookConfigError::at_hook(path, id, "tools", "tool pattern is blank")
        }
        ToolMatcherError::UnsupportedGlob { pattern } => HookConfigError::at_hook(
            path,
            id,
            "tools",
            place(
                &pattern,
                "a tool pattern is unsupported; use a name or a single trailing '*'".to_owned(),
            ),
        ),
        ToolMatcherError::ServerTool { pattern, kind } => HookConfigError::at_hook(
            path,
            id,
            "tools",
            place(&pattern, format!("hooks can't name {kind} tools yet")),
        ),
        ToolMatcherError::UnknownTool { pattern } => HookConfigError::at_hook(
            path,
            id,
            "tools",
            place(
                &pattern,
                format!(
                    "a tool is not in the canonical tool list: {}",
                    canonical_tools.join(", ")
                ),
            ),
        ),
    })
}

fn resolve_command(
    path: &Path,
    id: &str,
    command: Vec<String>,
    source: HookSource,
    project_root: Option<&Path>,
) -> Result<(PathBuf, Vec<String>), HookConfigError> {
    let Some(program) = command.first() else {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "command",
            "command argv is empty",
        ));
    };
    if program.trim().is_empty() {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "command",
            "command program is blank",
        ));
    }

    let program_path = PathBuf::from(program);
    let is_path_form =
        program_path.is_absolute() || program.contains('/') || program.contains('\\');
    if source == HookSource::Project && !is_path_form {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "command",
            "project hooks must name a program by path, not a bare PATH name; \
             use './relative/path' or an absolute path",
        ));
    }

    let executable =
        if let Some(root) = project_root.filter(|_| !program_path.is_absolute() && is_path_form) {
            // Resolve once at load so diagnostics and the trust prompt show the exact
            // file that will be executed, not a path relative to whatever cwd applies.
            join_relative(root, &program_path)
        } else {
            program_path
        };

    if executable.is_absolute() && !executable.exists() {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "command",
            "hook program does not exist",
        ));
    }
    let mut display_command = command;
    display_command[0] = rho_other_agents::paths::display(&executable);
    Ok((executable, display_command))
}

/// Joins `relative` onto `root`, dropping `./` segments so the rendered path a
/// user is asked to trust reads like the file it points at.
fn join_relative(root: &Path, relative: &Path) -> PathBuf {
    let mut joined = root.to_path_buf();
    for component in relative.components() {
        match component {
            std::path::Component::CurDir => {}
            other => joined.push(other),
        }
    }
    joined
}

fn parse_timeout(path: &Path, id: &str, raw: &str) -> Result<Duration, HookConfigError> {
    let timeout = humantime::parse_duration(raw.trim()).map_err(|_| {
        // Not the parser's own words: they quote the value.
        HookConfigError::at_hook(path, id, "timeout", "must be a duration such as \"30s\"")
    })?;
    if timeout.is_zero() {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "timeout",
            "timeout must be greater than zero",
        ));
    }
    if timeout > MAX_HOOK_TIMEOUT {
        return Err(HookConfigError::at_hook(
            path,
            id,
            "timeout",
            format!(
                "timeout exceeds the {} second maximum",
                MAX_HOOK_TIMEOUT.as_secs()
            ),
        ));
    }
    Ok(timeout)
}

fn validate_env(
    path: &Path,
    id: &str,
    mut names: Vec<String>,
) -> Result<Vec<String>, HookConfigError> {
    for name in &names {
        if name.trim().is_empty() {
            return Err(HookConfigError::at_hook(
                path,
                id,
                "env",
                "environment variable name is blank",
            ));
        }
        if name.contains('=') {
            return Err(HookConfigError::at_hook(
                path,
                id,
                "env",
                "a name/value pair is listed; list only variable names",
            ));
        }
    }
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

fn known_events() -> String {
    HookEventKind::ALL
        .iter()
        .map(|event| event.wire_name())
        .chain(
            WorkflowHookEventKind::ALL
                .iter()
                .map(|event| event.wire_name()),
        )
        .chain([ConfiguredHookEvent::TriggerHeld.wire_name()])
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
