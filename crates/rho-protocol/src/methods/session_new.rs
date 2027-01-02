//! Building [`SessionNewParams`]: what a client may ask of a new session.

use std::{collections::BTreeMap, path::PathBuf};

use super::{ClientEnvironment, SessionId, SessionNewParams, SessionSetup};

impl SessionNewParams {
    /// A session at `cwd` with every other choice left to the daemon.
    pub fn new(cwd: PathBuf, environment: ClientEnvironment) -> Self {
        Self {
            cwd,
            environment,
            agent: None,
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
            runtime: None,
            started_by: None,
            started_by_machine: None,
            runtime_options: BTreeMap::new(),
            permission_mode: None,
            worktree_repos: Vec::new(),
            unattended: false,
        }
    }

    #[must_use]
    pub fn agent(self, agent: Option<String>) -> Self {
        Self { agent, ..self }
    }

    #[must_use]
    pub fn setup(self, setup: SessionSetup) -> Self {
        Self { setup, ..self }
    }

    #[must_use]
    pub fn parent(self, parent: Option<SessionId>) -> Self {
        Self { parent, ..self }
    }

    #[must_use]
    pub fn grant(self, grant: Option<super::SessionGrant>) -> Self {
        Self { grant, ..self }
    }

    #[must_use]
    pub fn worktree(self, worktree: bool) -> Self {
        Self { worktree, ..self }
    }

    #[must_use]
    pub fn runtime(self, runtime: Option<super::AgentRuntime>) -> Self {
        Self { runtime, ..self }
    }

    /// The session, with nobody there ([`Self::unattended`]).
    #[must_use]
    pub fn unattended(self) -> Self {
        Self {
            unattended: true,
            ..self
        }
    }

    /// The session, opening the session in `mode` ([`Self::permission_mode`]).
    #[must_use]
    pub fn permission_mode(self, mode: super::PermissionMode) -> Self {
        Self {
            permission_mode: Some(mode),
            ..self
        }
    }

    /// The session, its runtime's agent opening the session with `options`
    /// ([`Self::runtime_options`]).
    #[must_use]
    pub fn runtime_options(self, options: BTreeMap<String, String>) -> Self {
        Self {
            runtime_options: options,
            ..self
        }
    }

    /// The session, started by `machine`, a linked machine with no session of
    /// its own in the call ([`Self::started_by_machine`]).
    #[must_use]
    pub fn started_by_machine(self, machine: super::MachineStarter) -> Self {
        Self {
            started_by_machine: Some(machine),
            ..self
        }
    }

    /// The session, started by `started_by`, a session of another machine
    /// ([`Self::started_by`]).
    #[must_use]
    pub fn started_by(self, started_by: super::SessionAddress) -> Self {
        Self {
            started_by: Some(started_by),
            ..self
        }
    }
}
