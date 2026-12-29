//! Where a session sits among the sessions that started it, and the most
//! the call that started its turn may let it do (#1765).
//!
//! One [`CallerContext`] travels the whole chain:
//! - the session-control core (`app::session_control`) names it as the grant
//!   of every session it starts or prompts, one level deeper and with the
//!   caller's scope; the daemon records it on the session's job and writes
//!   it into the session's environment (#1780), which the session's
//!   processes inherit, so a `rho mcp serve` a session's shell runs reads it
//!   from its environment;
//! - rho's MCP client sends the calling session's current context with every
//!   call to a server that accepts it ([`CallerContext::to_send`]), so a long-running
//!   server, such as a stdio `rho mcp serve` started when the session loaded,
//!   or one reached over HTTP, answers for the turn that calls it, not for the
//!   one that was current when it started.
//!
//! The depth guards against runaway recursion and the scope keeps a grant's
//! limits on the sessions it starts. Neither is a sandbox: a session with a
//! shell can reach the daemon's socket directly.

use std::{ffi::OsString, path::PathBuf};

use anyhow::Context;
use rho_protocol::ClientEnvironment;
use serde::{Deserialize, Serialize};

use rho_other_agents::{client_variables, permission::PermissionMode};

/// The variable that carries a session's nesting depth to the processes it
/// starts. A session a person starts has none, depth 0.
pub(crate) const SESSION_DEPTH_ENV: &str = "RHO_SESSION_DEPTH";

/// The variable that carries a session's [`Scope`], as JSON, to the processes
/// it starts. Absent when the scope is [`Scope::FULL`].
pub(crate) const SESSION_SCOPE_ENV: &str = "RHO_SESSION_SCOPE";

/// Both variables of a context, for code that forwards or clears them together.
pub(crate) const ENV_NAMES: [&str; 2] = [SESSION_DEPTH_ENV, SESSION_SCOPE_ENV];

/// The variable that names a session to the commands it runs, which so say
/// whose they are: `rho triggers` counts what one adds as that session's
/// agent's. Only the daemon sets it, for each session it runs
/// ([`crate::session_environment::SessionEnvironment::name_session`]), and
/// none for what a person runs. A value a client sent reaches no command; in
/// a prompt it says whose shell sent it.
pub(crate) const SESSION_ID_ENV: &str = "RHO_SESSION_ID";

/// `environment` without what says which session a process is of, which the
/// daemon's own has when a command of one started it: for what the daemon
/// runs for a person's login or for another machine, which are in none.
pub(crate) fn outside_sessions(environment: ClientEnvironment) -> ClientEnvironment {
    let of_session = |name: &str| {
        let mut names = ENV_NAMES.iter().chain([&SESSION_ID_ENV]);
        names.any(|of_session| client_variables::same_name(name, of_session))
    };
    environment
        .into_iter()
        .filter(|(name, _)| !of_session(name))
        .collect()
}

/// The key of the context in a request's `_meta`, and of the experimental
/// capability a server declares to say it reads it. A client sends the
/// context in `_meta` only to a server that declares it. The environment
/// variables still reach every process a session starts, stdio MCP servers
/// included, since a client cannot tell a rho server before starting it.
pub(crate) const META_KEY: &str = "rho/caller";

/// What a grant lets its holder do to sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Access {
    /// List, read, and wait for sessions.
    Read,
    /// Also start, prompt, steer, and cancel them, and answer their
    /// questions: a session's agent only those of sessions it started, or
    /// passed up to it.
    Write,
}

impl Access {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// The workspaces a grant reaches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Workspaces {
    Any,
    /// These directories and everything under them, as canonical paths,
    /// or, for a linked machine's, as named for it (`rho mcp token rotate
    /// --machine NAME:PATH`), which that machine holds its resolved
    /// workspaces to.
    Only(Vec<PathBuf>),
}

impl Workspaces {
    /// Whether `workspace`, a canonical path, is one the grant reaches,
    /// however each is written: a Windows root and workspace, here or on a
    /// linked machine, may differ by the verbatim prefix or by separators.
    pub(crate) fn allows(&self, workspace: &std::path::Path) -> bool {
        match self {
            Self::Any => true,
            Self::Only(allowed) => allowed
                .iter()
                .any(|root| crate::paths::is_within(workspace, root)),
        }
    }

    /// The workspaces either reaches.
    pub(crate) fn union(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Any, _) | (_, Self::Any) => Self::Any,
            (Self::Only(left), Self::Only(right)) => {
                let mut either: Vec<PathBuf> = left.iter().chain(right).cloned().collect();
                either.sort();
                either.dedup();
                Self::Only(either)
            }
        }
    }

    /// The workspaces both reach: of two nested roots, the deeper one.
    fn intersect(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Any, reached) | (reached, Self::Any) => reached.clone(),
            (Self::Only(left), Self::Only(right)) => {
                let mut both: Vec<PathBuf> = left
                    .iter()
                    .filter(|root| other.allows(root))
                    .chain(right.iter().filter(|root| self.allows(root)))
                    .cloned()
                    .collect();
                both.sort();
                both.dedup();
                Self::Only(both)
            }
        }
    }
}

/// The most a caller may do through session control: its access, the
/// workspaces it reaches, and, for a line of sessions a linked machine
/// started (`docs/mesh.md`), that machine and the most permissive mode its
/// sessions may run in. Only a writer starts or prompts sessions, so the
/// access a session inherits is write today; it is carried so the contract
/// stays one scope on both sides.
///
/// Unknown fields are refused: a newer rho's narrowing field must fail at an
/// older server rather than be dropped and widen the caller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scope {
    pub(crate) access: Access,
    pub(crate) workspaces: Workspaces,
    /// The linked machine whose call this line of sessions descends from:
    /// its sessions use session control on this machine only, so a link is
    /// never chained through a second (the origin stamp). Never cleared:
    /// every scope below it keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<rho_protocol::DaemonId>,
    /// The most permissive mode a session this caller starts may run in,
    /// and one it prompts may be running in: a linked machine's grant's,
    /// carried down the line it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) max_mode: Option<ModeCap>,
}

/// The most permissive permission mode a scope lets the sessions it starts
/// or prompts run in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ModeCap(pub(crate) PermissionMode);

impl ModeCap {
    /// What stands in for a mode nobody knows.
    pub(crate) const STRICTEST: Self = Self(PermissionMode::Plan);

    /// Whether a session in `mode` runs within the cap.
    pub(crate) fn allows(self, mode: PermissionMode) -> bool {
        mode.restrictiveness_rank() <= self.0.restrictiveness_rank()
    }

    /// The cap a wire grant names, `mode`: one this rho does not know is
    /// read as the most restrictive, never as no cap.
    pub(crate) fn from_wire(mode: rho_protocol::PermissionMode) -> Self {
        PermissionMode::try_from(mode).map_or(Self::STRICTEST, Self)
    }

    /// The more restrictive of two caps.
    pub(crate) fn lower(self, other: Self) -> Self {
        if other.0.restrictiveness_rank() < self.0.restrictiveness_rank() {
            other
        } else {
            self
        }
    }
}

impl TryFrom<String> for ModeCap {
    type Error = String;

    fn try_from(mode: String) -> Result<Self, String> {
        mode.parse()
            .map(Self)
            .map_err(|_| format!("{mode:?} is not a permission mode"))
    }
}

impl From<ModeCap> for String {
    fn from(cap: ModeCap) -> Self {
        cap.0.as_str().to_owned()
    }
}

impl Scope {
    /// No limit: a person's own authority over their sessions.
    pub(crate) const FULL: Self = Self::of(Access::Write, Workspaces::Any);

    /// `access` to `workspaces`, on this machine or any linked one, in any
    /// mode.
    pub(crate) const fn of(access: Access, workspaces: Workspaces) -> Self {
        Self {
            access,
            workspaces,
            origin: None,
            max_mode: None,
        }
    }

    /// What both scopes allow, so a scope passed down only ever narrows: a
    /// linked machine's origin stamp, once either has one, stays.
    pub(crate) fn intersect(&self, other: &Self) -> Self {
        Self {
            access: self.access.min(other.access),
            workspaces: self.workspaces.intersect(&other.workspaces),
            origin: self.origin.clone().or_else(|| other.origin.clone()),
            max_mode: match (self.max_mode, other.max_mode) {
                (Some(left), Some(right)) => Some(left.lower(right)),
                (cap, None) | (None, cap) => cap,
            },
        }
    }
}

/// A calling session's place and scope. There is deliberately no `Default`:
/// the root context has full scope, and should be asked for by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CallerContext {
    pub(crate) depth: u32,
    pub(crate) scope: Scope,
}

impl CallerContext {
    /// A person's, or an outside agent's, or a process no session started:
    /// depth 0 and [`Scope::FULL`].
    pub(crate) const ROOT: Self = Self {
        depth: 0,
        scope: Scope::FULL,
    };

    /// Whether this is [`Self::ROOT`], which limits nothing.
    pub(crate) fn is_root(&self) -> bool {
        *self == Self::ROOT
    }

    /// The context of a session this one's turn starts: one level deeper,
    /// with the same scope.
    pub(crate) fn child(&self) -> Self {
        Self {
            depth: self.depth.saturating_add(1),
            scope: self.scope.clone(),
        }
    }

    /// This context held to `limit`: no shallower, and with no more scope.
    pub(crate) fn within(&self, limit: &Self) -> Self {
        Self {
            depth: self.depth.max(limit.depth),
            scope: self.scope.intersect(&limit.scope),
        }
    }

    /// This context, at its own depth, with no more scope than `scope`.
    pub(crate) fn narrowed_to(&self, scope: &Scope) -> Self {
        Self {
            depth: self.depth,
            scope: self.scope.intersect(scope),
        }
    }

    /// The context in an environment, read through `read`: a process's own,
    /// or a session's. A variable that is set but does not parse is an
    /// error, never the unlimited default.
    pub(crate) fn from_env(read: impl Fn(&str) -> Option<OsString>) -> anyhow::Result<Self> {
        let text = |name: &str| {
            read(name)
                .map(|value| {
                    value
                        .into_string()
                        .map_err(|value| anyhow::anyhow!("{name}={value:?} is not UTF-8"))
                })
                .transpose()
        };
        let depth = match text(SESSION_DEPTH_ENV)? {
            Some(depth) => depth
                .parse()
                .with_context(|| format!("{SESSION_DEPTH_ENV}={depth:?} is not a depth"))?,
            None => 0,
        };
        let scope = match text(SESSION_SCOPE_ENV)? {
            Some(scope) => serde_json::from_str(&scope)
                .with_context(|| format!("{SESSION_SCOPE_ENV}={scope:?} is not a scope"))?,
            None => Scope::FULL,
        };
        Ok(Self { depth, scope })
    }

    /// The variables that carry this context to a child: the depth always,
    /// the scope unless it is [`Scope::FULL`].
    pub(crate) fn env(&self) -> Vec<(&'static str, String)> {
        let mut variables = vec![(SESSION_DEPTH_ENV, self.depth.to_string())];
        if self.scope != Scope::FULL {
            let scope = serde_json::to_string(&self.scope)
                .expect("a scope is plain data and always encodes");
            variables.push((SESSION_SCOPE_ENV, scope));
        }
        variables
    }

    /// The context a request's `_meta` carries under [`META_KEY`], if it
    /// carries one.
    pub(crate) fn from_meta(
        meta: &serde_json::Map<String, serde_json::Value>,
    ) -> anyhow::Result<Option<Self>> {
        meta.get(META_KEY)
            .map(|value| {
                Self::deserialize(value)
                    .with_context(|| format!("request `_meta.{META_KEY}` is not a caller context"))
            })
            .transpose()
    }

    /// A request's `_meta` carrying this context, for [`Self::from_meta`].
    pub(crate) fn to_meta(&self) -> serde_json::Map<String, serde_json::Value> {
        let value =
            serde_json::to_value(self).expect("a caller context is plain data and always encodes");
        serde_json::Map::from_iter([(META_KEY.to_owned(), value)])
    }

    /// The context to send a server with `capabilities` on a call from a
    /// session whose environment is now `environment`: `None` unless the
    /// server declared [`META_KEY`]. A context the environment holds but that
    /// does not parse is an error, so the call fails rather than going out
    /// without its limits.
    pub(crate) fn to_send(
        capabilities: &rmcp::model::ServerCapabilities,
        environment: &rho_other_agents::ambient::Ambient,
    ) -> anyhow::Result<Option<Self>> {
        if !Self::accepted_by(capabilities) {
            return Ok(None);
        }
        Self::from_env(|name| environment.read_os(name)).map(Some)
    }

    /// Whether a server with `capabilities` declared it reads the context.
    pub(crate) fn accepted_by(capabilities: &rmcp::model::ServerCapabilities) -> bool {
        capabilities
            .experimental
            .as_ref()
            .is_some_and(|accepted| accepted.contains_key(META_KEY))
    }

    /// The experimental capability a server that reads the context declares.
    pub(crate) fn capability() -> rmcp::model::ExperimentalCapabilities {
        [(META_KEY.to_owned(), serde_json::Map::new())].into()
    }
}

impl From<rho_protocol::SessionGrant> for CallerContext {
    fn from(grant: rho_protocol::SessionGrant) -> Self {
        let rho_protocol::SessionGrant {
            depth,
            access,
            workspaces,
            origin,
            max_permission_mode,
        } = grant;
        Self {
            depth,
            scope: Scope {
                access: match access {
                    rho_protocol::GrantAccess::Read => Access::Read,
                    rho_protocol::GrantAccess::Write => Access::Write,
                },
                workspaces: workspaces.into(),
                origin,
                max_mode: max_permission_mode.map(ModeCap::from_wire),
            },
        }
    }
}

impl From<CallerContext> for rho_protocol::SessionGrant {
    fn from(context: CallerContext) -> Self {
        let CallerContext {
            depth,
            scope:
                Scope {
                    access,
                    workspaces,
                    origin,
                    max_mode,
                },
        } = context;
        Self {
            depth,
            access: match access {
                Access::Read => rho_protocol::GrantAccess::Read,
                Access::Write => rho_protocol::GrantAccess::Write,
            },
            workspaces: workspaces.into(),
            origin,
            max_permission_mode: max_mode.map(|cap| cap.0.into()),
        }
    }
}

impl From<rho_protocol::GrantWorkspaces> for Workspaces {
    fn from(workspaces: rho_protocol::GrantWorkspaces) -> Self {
        match workspaces {
            rho_protocol::GrantWorkspaces::Any => Self::Any,
            rho_protocol::GrantWorkspaces::Only(roots) => Self::Only(roots),
        }
    }
}

impl From<Workspaces> for rho_protocol::GrantWorkspaces {
    fn from(workspaces: Workspaces) -> Self {
        match workspaces {
            Workspaces::Any => Self::Any,
            Workspaces::Only(roots) => Self::Only(roots),
        }
    }
}

#[cfg(test)]
#[path = "caller_context_tests.rs"]
mod tests;
