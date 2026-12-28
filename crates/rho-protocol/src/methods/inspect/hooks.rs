//! [`super::SessionReport::Hooks`]: the session's hooks files read again,
//! checked against the hooks the session runs, and what those did recently.
//! Reading it changes nothing; [`super::super::SESSION_HOOKS_RELOAD`] loads
//! what the files say into the session.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The session's hooks and their recent activity.
///
/// The report reads the hooks files again but leaves the session's hooks as
/// they are: a session runs the hooks it loaded when it opened, or when its
/// hooks were last reloaded. Each hook's [`HookStatus`] says whether the
/// session runs it as its file now defines it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): mark SessionHooksReport #[non_exhaustive] and build it with a constructor, so a part added in a minor breaks no struct literal or destructuring.
///
/// Its fields are public and it is not `#[non_exhaustive]`, so `missing`,
/// added in a minor, breaks Rust code that builds it with a struct literal,
/// as a client's fake daemon does, or destructures it without `..`; the wire
/// only gained an optional field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionHooksReport {
    /// Whether the session runs hooks: false when it started without them,
    /// because none were configured or a hook started the session. Its
    /// report still lists what its files define.
    pub enabled: bool,
    /// The hooks files that load, in load order: the user's, then the
    /// project's. While a file is [`Self::invalid`], the files the session
    /// loaded its hooks from instead.
    pub files: Vec<PathBuf>,
    /// The project's hooks file, when it is skipped because the session
    /// does not trust the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_untrusted: Option<SkippedHooksFile>,
    /// A hooks file that now may miss a blocking hook: it could not be read,
    /// or an entry of it that blocks tools, or may, is wrong. A reload is
    /// refused while it is, so the session keeps the hooks it runs, and the
    /// report lists those.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invalid: Option<InvalidHooksFile>,
    /// What the session runs without because a hooks file is wrong, as of
    /// when it loaded its hooks, and what the sessions and subagents it
    /// started do. A person should see it for as long as it is listed:
    /// [`MissingHook::may_block`] says whether a tool may run that a hook
    /// would have stopped. Reloading the hooks once the file is right clears
    /// it. Empty from a daemon of an earlier minor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<MissingHook>,
    /// Every hook the files define: those that load in the order they run,
    /// the user's file then the project's, each in file order; then the
    /// [`HookStatus::Off`] ones their files turn off, in the same order;
    /// then those of the skipped file; then the [`HookStatus::Stale`] ones
    /// the session still runs. An edited hook is listed twice under its id, pending and
    /// stale, so key hooks by more than their id. Each hook is checked on its
    /// own: hooks the session runs in another order than the file now lists
    /// them stay active.
    pub hooks: Vec<HookContract>,
    /// The latest hook invocations, oldest first. rho keeps a bounded
    /// number of them.
    pub recent_activity: Vec<HookActivityRecord>,
}

/// A hooks file the session did not load because it does not trust the
/// project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkippedHooksFile {
    pub path: PathBuf,
    /// What is wrong in the file, without its `path`: why it could not be
    /// read or parsed, so none of its hooks are listed, or else its first
    /// wrong entry, which alone is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// An entry of a hooks file, or a whole file, that does not run because
/// something in it is wrong. Every other entry and file still does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct MissingHook {
    /// The hooks file.
    pub path: PathBuf,
    /// The entry's id, as its file gives it. Absent for a file that could
    /// not be read, and for an entry whose id is what is wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    /// What is wrong, as rho words it, naming the entry but not the `path`.
    pub error: String,
    /// Whether it blocks tools, or may: rho cannot always tell.
    pub may_block: bool,
}

impl MissingHook {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, hook: Option<String>, error: String, may_block: bool) -> Self {
        Self {
            path,
            hook,
            error,
            may_block,
        }
    }
}

/// A hooks file a reload refuses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InvalidHooksFile {
    pub path: PathBuf,
    /// What is wrong with it, as rho words it, without its `path`.
    pub error: String,
}

/// What one hook executes, shown so a person can judge it before trusting
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookContract {
    /// The hook's id, qualified by its file, such as `project:fmt`.
    pub id: String,
    pub status: HookStatus,
    /// The event that runs it.
    pub event: HookEvent,
    /// The tools whose events run it; only tool events use it.
    pub tools: HookTools,
    /// The program and its arguments, resolved.
    pub command: Vec<String>,
    pub working_directory: PathBuf,
    /// How long it may run before rho stops it, in milliseconds.
    pub timeout_ms: u64,
    /// The names of the environment variables the program receives.
    pub environment: Vec<String>,
    /// Problems found at load that do not stop it from running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<HookWarning>,
}

/// Whether a hook runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookStatus {
    /// It runs on its event.
    Active,
    /// It belongs to a project file the session does not trust, so it does
    /// not run.
    Untrusted,
    /// Its file loads, but another hooks file a session would load is
    /// invalid, so a session runs no hooks at all. Only a daemon of an
    /// earlier minor sends it, in [`crate::HOOKS_LIST`].
    ///
    /// NEXT_MAJOR(rho-protocol): remove HookStatus::Disabled, which no daemon sends since one wrong hooks file stopped switching off the other.
    Disabled,
    /// Its file defines it, but the session does not run it as defined: the
    /// file changed since the session loaded its hooks. Reloading them loads
    /// it.
    Pending,
    /// Its file defines it, but the session does not run it as defined, and
    /// a reload would be refused: the files define a hook of a kind
    /// (blocking or observing) the session started without, which a reload
    /// cannot add. It runs once the session is opened again.
    NeedsReopen,
    /// The session runs it as its file defined it when the session loaded
    /// its hooks, but the file no longer does. Reloading them drops it,
    /// unless a [`HookStatus::NeedsReopen`] hook refuses the reload.
    Stale,
    /// Its file sets `enabled = false`, so it does not run. The file's
    /// status wins over it: a hook of an untrusted file is
    /// [`HookStatus::Untrusted`], and one of a disabled file
    /// [`HookStatus::Disabled`], whether or not it is on.
    Off,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// An event a hook runs on, by the name a hooks file gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookEvent {
    SessionStarted,
    /// A tool call is about to be authorized. The only event whose hooks
    /// can stop what follows.
    BeforeToolUse,
    AfterToolUse,
    RunCompleted,
    RunFailed,
    /// A run waits for a person: an approval, a plan approval, or a
    /// question.
    InputRequested,
    SessionCompleted,
    SessionFailed,
    WorkflowStarted,
    WorkflowNodeStarted,
    WorkflowNodeFinished,
    WorkflowCompleted,
    WorkflowFailed,
    WorkflowCancelled,
    /// Something keeps a trigger from running, and a person should look.
    TriggerHeld,
    /// An event this crate does not know, including one the daemon's own
    /// rho does not name.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The tools whose events run a hook.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookTools {
    /// Every tool: the hooks file names none.
    All,
    /// The tools the hooks file names, in its order. Each pattern is a tool
    /// name, or a name prefix ending in one `*`.
    Matching { patterns: Vec<String> },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A problem with a hook that does not stop it from running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookWarning {
    /// It names some edit tools but not these. A session registers one edit
    /// tool, chosen by its provider and configuration, so the hook stops
    /// running when that choice changes.
    MissingEditTools { tools: Vec<String> },
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One recorded hook invocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookActivityRecord {
    /// The id of the hook that ran; absent when none did, as for an event
    /// the queue of observing hooks dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    pub event: HookEvent,
    pub outcome: HookOutcome,
    /// How long the hook ran, in milliseconds, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Whether rho cut the hook's output short.
    pub output_truncated: bool,
}

/// What one hook invocation resulted in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookOutcome {
    /// A blocking hook let the action go ahead.
    Continued,
    /// A blocking hook stopped the action.
    Denied { reason: String },
    /// An observing hook ran.
    Observed,
    /// The hook itself failed, or the event could not be delivered to the
    /// observing hooks (then no hook is named). A blocking hook's failure
    /// denies the action.
    Failed { reason: String },
    /// The queue of observing hooks was full, so the event was dropped.
    Dropped,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
