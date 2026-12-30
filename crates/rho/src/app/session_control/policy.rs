//! What a caller of the session-control core may do, and the budgets that
//! bound it. Every refusal names what it enforces: a missing scope names the
//! action, a workspace outside the grant names the allowed list, and a cap
//! names its budget, its limit, and the value asked for.

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
};

use rho_protocol::ClientEnvironment;

use crate::caller_context::{Access, CallerContext, Scope};
use rho_other_agents::grant_limits::Workspaces;

/// How many sessions one holder of `rho mcp serve` may have running unless
/// `--max-sessions` says otherwise.
//
// Matches `behavior.agent_concurrency`'s default, the agent runs the daemon
// already runs at once (`config::DEFAULT_AGENT_CONCURRENCY`). The daemon's
// `sessions` tool queues in that budget instead, under a higher tripwire
// (`DAEMON_MAX_SESSIONS`).
pub(crate) const DEFAULT_MAX_SESSIONS: u32 = crate::config::DEFAULT_AGENT_CONCURRENCY.get() as u32;

/// How many sessions a daemon session may have running or queued through
/// its `sessions` tool. Their turns wait `queued` for the daemon's agent
/// budget; this only stops a runaway loop of starts, each of which opens a
/// session (and maybe a worktree) before its turn queues.
//
// Tripwire: the highest number `behavior.agent_concurrency` takes
// (`config::MAX_AGENT_CONCURRENCY`), so no budget a person sets is refused
// before it is queued. With no cap there, there is none here either
// (`Limits::max_sessions`).
pub(crate) const DAEMON_MAX_SESSIONS: u32 = crate::config::MAX_AGENT_CONCURRENCY.get() as u32;

/// One session-control action. Each maps one to one onto the protocol:
/// `rho/job/list`, an attach's replay, `rho/session/new` and `prompt`,
/// `steer`, `cancel`, an attach followed until the turn ends, and
/// `rho/session/answer_question`, or for an agent outside any session
/// `rho/session/answer_question_by_agent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Action {
    List,
    Read,
    New,
    Prompt,
    Steer,
    Cancel,
    Wait,
    /// Answer a question a session asks: a calling session one a session
    /// it started asks, and an agent outside any session one of any session
    /// its grant reaches.
    Answer,
}

impl Action {
    /// Every action, in the order adapters present them.
    pub(crate) const ALL: [Self; 8] = [
        Self::List,
        Self::Read,
        Self::New,
        Self::Prompt,
        Self::Steer,
        Self::Cancel,
        Self::Wait,
        Self::Answer,
    ];

    /// The action's name, as adapters expose it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Read => "read",
            Self::New => "new",
            Self::Prompt => "prompt",
            Self::Steer => "steer",
            Self::Cancel => "cancel",
            Self::Wait => "wait",
            Self::Answer => "answer",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.name() == name)
    }

    /// The access the action needs: watching, or acting on a session.
    pub(crate) fn needs(self) -> Access {
        match self {
            Self::List | Self::Read | Self::Wait => Access::Read,
            Self::New | Self::Prompt | Self::Steer | Self::Cancel | Self::Answer => Access::Write,
        }
    }
}

/// Who holds a grant, as refusals and the per-holder session count name it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Holder {
    /// A `rho mcp serve` over stdio, serving whoever started it, by the
    /// id the process made at startup ([`Grant::local`]): each such server
    /// is a holder of its own, so one's slow start or full cap never holds
    /// up another's.
    Local(String),
    /// The holder of an MCP server token, by its name.
    Token(String),
    /// A session's agent, through the native `sessions` tool.
    Session(rho_protocol::SessionId),
}

impl fmt::Display for Holder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(_) => formatter.write_str("this server's caller"),
            Self::Token(name) => write!(formatter, "token {name:?}"),
            Self::Session(session) => write!(formatter, "session {session}"),
        }
    }
}

/// What one caller may do: whose it is, its scope on this machine, and
/// the machines linked with this one it reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    pub(crate) holder: Holder,
    pub(crate) scope: Scope,
    pub(crate) machines: MachineReach,
}

/// The machines linked with this one a grant reaches, and the folders it
/// reaches on each, which are that machine's paths. Each machine's link
/// grant holds the call again there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MachineReach {
    /// Every linked machine, in the grant's own workspaces: a session's
    /// agent's, and a stdio server's caller's. Those workspaces are this
    /// machine's paths, so a grant held to folders reaches no other
    /// machine.
    Scoped,
    /// Only the machines named, each by its link's name or its daemon's
    /// id, in the folders named for it: an MCP server token's (`rho mcp
    /// token rotate --machine`). Naming none reaches no other machine.
    Named(BTreeMap<String, Workspaces>),
}

impl MachineReach {
    /// None of them: a [`Self::Named`] that names no machine.
    pub(crate) fn none() -> Self {
        Self::Named(BTreeMap::new())
    }
}

impl Grant {
    /// Every workspace with `access`, for the caller of stdio server
    /// `server`, the id its process made at startup.
    pub(crate) fn local(access: Access, server: String) -> Self {
        Self {
            holder: Holder::Local(server),
            scope: Scope::of(access, Workspaces::Any),
            machines: MachineReach::Scoped,
        }
    }

    /// Refuses `action` unless the grant's access covers it.
    pub(crate) fn permit(&self, action: Action) -> Result<(), Refusal> {
        if self.scope.access >= action.needs() {
            return Ok(());
        }
        Err(Refusal::Access {
            holder: self.holder.clone(),
            action,
            has: self.scope.access,
        })
    }

    /// Refuses a session in `workspace`, a canonical path, unless the
    /// grant reaches it.
    pub(crate) fn reach(&self, workspace: &Path) -> Result<(), Refusal> {
        match &self.scope.workspaces {
            Workspaces::Only(allowed) if !self.scope.workspaces.allows(workspace) => {
                Err(Refusal::Workspace {
                    holder: self.holder.clone(),
                    workspace: workspace.to_path_buf(),
                    allowed: allowed.clone(),
                })
            }
            _ => Ok(()),
        }
    }
}

/// One call's caller (#1765): the grant its transport gave, narrowed by the
/// scope of the session that calls, and that session's nesting depth.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Caller {
    pub(crate) grant: Grant,
    /// The calling session's depth: 0 for a person, or for an outside agent.
    pub(crate) depth: u32,
    /// The calling session, when the front end knows it, as the native
    /// `sessions` tool does: a session it starts records the job writing it
    /// as its parent and shares the daemon-wide agent budget (#1714).
    pub(crate) session: Option<rho_protocol::SessionId>,
    /// The environment of the process or session that calls, which the
    /// sessions it starts or prompts run with; the daemon sets the grant
    /// the core names for them in it.
    pub(crate) environment: ClientEnvironment,
    /// Where the daemon tells the calling session of the turns its `new`
    /// and `prompt` start, when it has an inbox (see `app::peer_sessions`):
    /// only a daemon session's native tool does.
    pub(crate) told: Option<crate::app::peer_sessions::PeerInbox>,
    /// The workspace the calling session's tools resolve paths in, whose
    /// rules a folder it names follows; `None` for any other caller.
    pub(crate) tool_workspace: Option<rho_sdk::Workspace>,
    pub(crate) limits: Limits,
}

impl Caller {
    /// The caller `grant`'s holder is from `context`, in `environment`,
    /// held to `limits`: a scope the calling session carries can only
    /// narrow the grant, never widen it.
    pub(crate) fn new(
        grant: Grant,
        context: &CallerContext,
        environment: ClientEnvironment,
        limits: Limits,
    ) -> Self {
        // A context held to folders names this machine's paths, which name
        // nothing on another machine: it leaves a token no other machine.
        let machines = match (&context.scope.workspaces, grant.machines) {
            (Workspaces::Only(_), MachineReach::Named(_)) => MachineReach::none(),
            (_, machines) => machines,
        };
        Self {
            grant: Grant {
                scope: grant.scope.intersect(&context.scope),
                machines,
                ..grant
            },
            depth: context.depth,
            session: None,
            environment,
            told: None,
            tool_workspace: None,
            limits,
        }
    }

    /// The agent of `session`, at the depth and scope of its `context`,
    /// in the session's `environment`, held to `limits`: it holds a full
    /// grant of its own, which only its context narrows.
    pub(crate) fn session(
        session: rho_protocol::SessionId,
        context: &CallerContext,
        environment: ClientEnvironment,
        limits: Limits,
    ) -> Self {
        let grant = Grant {
            holder: Holder::Session(session.clone()),
            scope: Scope::FULL,
            machines: MachineReach::Scoped,
        };
        Self {
            session: Some(session),
            ..Self::new(grant, context, environment, limits)
        }
    }

    /// Refuses a start deeper than the caller's [`Limits::max_depth`]. A
    /// prompt runs its target at the target's own depth, so only a start is
    /// counted.
    pub(crate) fn check_depth(&self) -> Result<(), Refusal> {
        let asked = self.depth.saturating_add(1);
        if asked > self.limits.max_depth {
            return Err(Refusal::Depth {
                limit: self.limits.max_depth,
                asked,
            });
        }
        Ok(())
    }

    /// The grant a session this caller starts or prompts runs under: one
    /// level deeper, and no more than the caller may do. The daemon opens a
    /// session it starts at that depth; a session it prompts keeps its own
    /// depth and takes only the scope (see `daemon_host::jobs`).
    pub(crate) fn child_context(&self) -> CallerContext {
        CallerContext {
            depth: self.depth.saturating_add(1),
            scope: self.grant.scope.clone(),
        }
    }
}

/// The caps a caller is held to, as its front end sets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// How many sessions the caller's holder may have running or queued at
    /// once, counting every call of the holder's the core admits:
    /// `rho mcp serve --max-sessions`, or for the `sessions` tool
    /// [`DAEMON_MAX_SESSIONS`] in the daemon and, outside it, the first
    /// calling session's `agent_concurrency`. `None` for no cap, as either
    /// has while `agent_concurrency` is `"unlimited"`.
    pub(crate) max_sessions: Option<u32>,
    /// The deepest a session the caller starts may run: the calling
    /// session's `behavior.max_session_depth`, or `rho mcp serve
    /// --max-depth`, which defaults to it.
    pub(crate) max_depth: u32,
}

impl Limits {
    /// No session at any depth: for a caller that only reads or follows,
    /// as a watch's check.
    pub(crate) const NONE: Self = Self {
        max_sessions: Some(0),
        max_depth: 0,
    };
}

/// Why the core refused an action. Its `Display` is what the caller sees.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refusal {
    #[error(
        "{holder} has {} access; `{}` needs {}",
        has.name(),
        action.name(),
        action.needs().name()
    )]
    Access {
        holder: Holder,
        action: Action,
        has: Access,
    },
    #[error(
        "{holder} may not reach workspace {}; it may reach: {}",
        workspace.display(),
        list_paths(allowed)
    )]
    Workspace {
        holder: Holder,
        workspace: PathBuf,
        allowed: Vec<PathBuf>,
    },
    /// A lead that named no workspace, whose folder rho would make in
    /// `leads`.
    #[error(
        "{holder} may not reach {}, where rho makes a lead's folder; name a folder it may reach as `workspace`: {}",
        leads.display(),
        list_paths(allowed)
    )]
    LeadFolder {
        holder: Holder,
        leads: PathBuf,
        allowed: Vec<PathBuf>,
    },
    #[error(
        "session depth budget: limit {limit}, asked {asked}; a session at depth {} may not start another (the limit is `behavior.max_session_depth` in config.toml, or `rho mcp serve --max-depth`)",
        asked - 1
    )]
    Depth { limit: u32, asked: u32 },
    #[error("concurrent sessions budget for {holder}: limit {limit}, asked {asked}")]
    Sessions {
        holder: Holder,
        limit: u32,
        asked: u32,
    },
}

/// `paths` for a refusal; "no workspace" when a grant narrowed by a calling
/// session's scope shares none with it.
fn list_paths(paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return "no workspace".to_owned();
    }
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
