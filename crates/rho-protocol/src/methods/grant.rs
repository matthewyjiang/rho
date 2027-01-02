//! What a session's turn may do to other sessions (#1780).

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What the turn a request starts may do through session control, the
/// `sessions` tool and `rho mcp serve`: how deep the session sits among the
/// sessions that started it, and the most it may do to others.
///
/// The request that opens or prompts a session names it
/// ([`super::SessionNewParams::grant`], [`super::SessionPromptParams::grant`]),
/// and the daemon keeps it on the session's job
/// ([`super::JobSummary::grant`]), so it is the daemon's record, not the
/// caller's environment, that says what a session may do. The daemon sets
/// `RHO_SESSION_DEPTH` and `RHO_SESSION_SCOPE` in the session's environment
/// from it, replacing any the client's environment carries.
///
/// It bounds session control, not the session: the depth stops a runaway
/// recursion and the scope keeps a caller's limits on the sessions it
/// starts. Neither is a sandbox for a session that can run commands.
///
/// Unknown fields are refused: a newer client's narrowing field must fail at
/// an older daemon rather than be dropped and record a wider grant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionGrant {
    /// How many sessions started one another to reach this one: 0 for a
    /// session a person opens, 1 for one that session's agent started.
    /// Fixed when the session opens: a prompt's depth is ignored, and the
    /// turn it starts runs at the session's own.
    pub depth: u32,
    pub access: GrantAccess,
    pub workspaces: GrantWorkspaces,
    /// The linked machine whose session-control call this session's line
    /// of sessions descends from: set for a session a linked machine
    /// started or prompted, and every session it starts in turn. It is
    /// never cleared down the line, and such a session's session control
    /// reaches this machine's sessions only, never another machine's, so a
    /// link is never chained through a second. Absent for a line a person
    /// started here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<super::DaemonId>,
    /// The most permissive mode a session this turn starts may run in, and
    /// one it prompts may be running in: the mode a linked machine's grant
    /// allows, carried down the line it started. A session asked to open
    /// above it ([`super::SessionNewParams::permission_mode`]) is refused,
    /// one that would open above it otherwise opens in the most permissive
    /// mode it offers within it, and a prompt of one running above it is
    /// refused. Absent for no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_permission_mode: Option<super::PermissionMode>,
}

/// What a grant lets its holder do to sessions. Both sides read it, and it
/// is closed: an access a daemon does not know must fail, never widen.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum GrantAccess {
    /// List, read, and wait for sessions.
    Read,
    /// Also start, prompt, steer, and cancel them, and answer the questions
    /// of sessions they started.
    Write,
}

/// The workspaces a grant reaches. Closed, as [`GrantAccess`] is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GrantWorkspaces {
    Any,
    /// These directories and everything under them, as canonical paths.
    Only(Vec<PathBuf>),
}
