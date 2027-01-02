//! A hooks file read and written one `[[hook]]` at a time, the user's or a
//! project's, so a settings screen can add, edit, turn off, or remove one
//! hook: `rho/hooks/config/*`.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ConfigRevision, SessionId};

/// Read the hooks of a hooks file, each as its `[[hook]]` table, with the
/// revision a [`HOOKS_CONFIG_SET`] sends back. A file that is not TOML, whose
/// `hook` is not an array of tables, or that has a hook without a string
/// `id` gets [`crate::ErrorCode::ConfigInvalid`]; fix it by hand. A daemon
/// that predates it answers [`crate::ErrorCode::MethodNotFound`].
///
/// [`super::HOOKS_FILE_GET`] reads the user's file whole, as text; see its
/// `# Next major` section.
pub const HOOKS_CONFIG_GET: &str = "rho/hooks/config/get";
/// Put or remove hooks of a hooks file in one atomic write. Needs capability
/// `answer`: a hook runs a command. A daemon that predates it answers
/// [`crate::ErrorCode::MethodNotFound`].
///
/// [`super::HOOKS_FILE_SET`] replaces the user's file whole, as text; see
/// its `# Next major` section.
pub const HOOKS_CONFIG_SET: &str = "rho/hooks/config/set";

/// Which hooks file a [`HOOKS_CONFIG_GET`] or [`HOOKS_CONFIG_SET`] is about.
/// The daemon reads it, so it has no `Unknown`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HooksConfigScope {
    /// The user's `~/.rho/hooks.toml`.
    User,
    /// The `.rho/hooks.toml` of the project a session opened in `workspace`
    /// loads: its repository's root, else `workspace` itself, as
    /// [`super::HOOKS_LIST`] finds it. `workspace` is the absolute path of
    /// an existing directory, parsed as `rho/session/new` parses its `cwd`.
    /// A project whose file is the user's, such as the home outside a
    /// repository, is refused with [`crate::ErrorCode::InvalidParams`].
    Project { workspace: PathBuf },
}

/// Which sessions a write of a hooks file reaches. The daemon reads it, so it
/// has no `Unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HooksReach {
    /// Those opened from then on. The ones already open keep their hooks
    /// until they reload them ([`super::SESSION_HOOKS_RELOAD`]).
    #[default]
    NewSessions,
    /// Also those the daemon has loaded that load the file: each runs what
    /// the write changed once its turn has ended, or at once between turns.
    /// It takes nothing else the file holds by then, such as an edit an agent
    /// made. A daemon that predates it changes no open session, and its
    /// answer has no [`HooksInOpenSessions`].
    OpenSessions,
}

impl HooksReach {
    pub(super) fn is_new_sessions(&self) -> bool {
        *self == Self::NewSessions
    }
}

/// What a write with [`HooksReach::OpenSessions`] comes to in the sessions
/// that are open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksInOpenSessions {
    /// The sessions that started without this kind of hook (blocking or
    /// observing). They keep the hooks they run until they are opened again;
    /// every other one takes the change.
    pub needs_reopen: Vec<SessionId>,
}

impl HooksInOpenSessions {
    /// Builds it from each of its fields.
    pub fn new(needs_reopen: Vec<SessionId>) -> Self {
        Self { needs_reopen }
    }
}

/// One `[[hook]]` of a hooks file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HookConfigEntry {
    /// Its `id`, as the file holds it.
    pub id: String,
    /// The table as the file holds it, as JSON, without its `id`: every key
    /// it sets, in file order, including any the daemon would refuse. A hook
    /// that would not load is still returned; [`super::HOOKS_LIST`] says why.
    pub value: Value,
}

impl HookConfigEntry {
    /// Builds it from each of its fields.
    pub fn new(id: String, value: Value) -> Self {
        Self { id, value }
    }
}

/// One change of a [`HOOKS_CONFIG_SET`]. The daemon reads it, so it has no
/// `Unknown`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HookConfigChange {
    /// Write the whole hook `id`: `value`, which must not hold `id`. A hook
    /// the file holds keeps its place and the comments around and inside
    /// it: a key `value` keeps is rewritten in place, one it leaves out is
    /// removed, and a new one goes last. A new `id` is added as the file's
    /// last `[[hook]]`. An `enabled` of `true`, the default, is not
    /// written, since rho before 3.10 refuses the key.
    Put { id: String, value: Value },
    /// Remove the hook `id`, which the file must hold.
    Remove { id: String },
}

impl HookConfigChange {
    /// The hook the change is to.
    pub fn id(&self) -> &str {
        match self {
            Self::Put { id, .. } | Self::Remove { id } => id,
        }
    }
}

/// Params of [`HOOKS_CONFIG_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksConfigGetParams {
    pub scope: HooksConfigScope,
}

impl HooksConfigGetParams {
    /// Builds it from each of its fields.
    pub fn new(scope: HooksConfigScope) -> Self {
        Self { scope }
    }
}

/// Result of [`HOOKS_CONFIG_GET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksConfigGetResponse {
    /// Where the file is, or would be, on the daemon's machine, without the
    /// verbatim prefix a Windows path resolves with.
    pub path: PathBuf,
    /// Send it with the next [`HOOKS_CONFIG_SET`]. It is the revision
    /// [`super::HOOKS_FILE_GET`] gives the same file: it changes with any
    /// byte of the file, comments included, and an absent file has its own.
    pub revision: ConfigRevision,
    /// In file order; empty when there is no file.
    pub hooks: Vec<HookConfigEntry>,
}

impl HooksConfigGetResponse {
    /// Builds it from each of its fields.
    pub fn new(path: PathBuf, revision: ConfigRevision, hooks: Vec<HookConfigEntry>) -> Self {
        Self {
            path,
            revision,
            hooks,
        }
    }
}

/// Params of [`HOOKS_CONFIG_SET`]. Every change lands, or none does, and a
/// refused one leaves the file as it was. Each hook a change puts must load
/// as a session would load it, and no other may stop loading. One that did not
/// load before may stay as it is, so a file with several wrong hooks can be
/// fixed one at a time; [`super::HOOKS_LIST`] names those left, or only the
/// first for a project's file the client does not trust. A daemon before rho
/// 3.36 refuses the changes while any hook does not load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksConfigSetParams {
    pub scope: HooksConfigScope,
    /// The revision the changes were made against. A stale one is refused
    /// with [`crate::ErrorCode::ConfigConflict`].
    pub revision: ConfigRevision,
    /// Applied in order.
    pub changes: Vec<HookConfigChange>,
    /// Absent reads as [`HooksReach::NewSessions`].
    #[serde(default, skip_serializing_if = "HooksReach::is_new_sessions")]
    pub reach: HooksReach,
}

impl HooksConfigSetParams {
    /// Builds it, for the sessions opened from then on.
    pub fn new(
        scope: HooksConfigScope,
        revision: ConfigRevision,
        changes: Vec<HookConfigChange>,
    ) -> Self {
        Self {
            scope,
            revision,
            changes,
            reach: HooksReach::default(),
        }
    }

    /// Reaches the sessions `reach` names.
    pub fn reaching(mut self, reach: HooksReach) -> Self {
        self.reach = reach;
        self
    }
}

/// Result of [`HOOKS_CONFIG_SET`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HooksConfigSetResponse {
    /// The file's revision with the changes.
    pub revision: ConfigRevision,
    /// What the changes come to in open sessions, when
    /// [`HooksConfigSetParams::reach`] asked for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_sessions: Option<HooksInOpenSessions>,
}

impl HooksConfigSetResponse {
    /// Builds it, saying nothing of open sessions.
    pub fn new(revision: ConfigRevision) -> Self {
        Self {
            revision,
            open_sessions: None,
        }
    }

    /// Says what the changes come to in open sessions.
    pub fn in_open_sessions(mut self, open: Option<HooksInOpenSessions>) -> Self {
        self.open_sessions = open;
        self
    }
}
