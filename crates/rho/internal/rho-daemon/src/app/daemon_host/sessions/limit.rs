//! What a linked machine may do to a session here ([`SessionLimit`]),
//! which its calls are held to (`daemon_host::mesh::linked`): the session
//! must work in one of its folders, and a session it prompts, steers or
//! answers must run in no more permissive a mode than its grant allows
//! ([`Sessions::prompt_within`] and the like).

use std::path::Path;

use rho_protocol::{ClientEnvironment, ErrorCode, RpcError, SessionId};

use super::{
    mode_cap, open::config_for_new, reopen::parse_session, runtime_modes::opens_in_auto,
    LoadedSession, Sessions, TurnSlot,
};
use rho_bot::Modes;
use rho_other_agents::{
    grant_limits::{ModeCap, Workspaces},
    permission::PermissionMode,
};
use rho_sessions::{
    app::session_address::Addressed,
    caller_context::{Access, CallerContext, Scope},
};

/// The most a linked machine's call may reach.
#[derive(Clone, Debug)]
pub(in crate::app::daemon_host) struct SessionLimit {
    /// The linked machine's daemon, which the sessions it starts or
    /// prompts carry as their origin.
    pub(in crate::app::daemon_host) peer: rho_protocol::DaemonId,
    /// What this machine calls the linked machine, for the refusal.
    pub(in crate::app::daemon_host) machine: String,
    /// The method the linked machine called, for the refusal.
    pub(in crate::app::daemon_host) call: &'static str,
    /// The most permissive mode a session it drives may run in.
    pub(in crate::app::daemon_host) max_mode: PermissionMode,
    /// The canonical folders a session it drives must work in.
    pub(in crate::app::daemon_host) workspaces: Workspaces,
    /// The session of the linked machine whose turn sends a prompt or
    /// steer, as its call names it ([`rho_protocol::SessionPromptQuery::from_address`]),
    /// checked to be that machine's; `None` for any other call.
    pub(in crate::app::daemon_host) sender: Option<Addressed>,
}

impl SessionLimit {
    /// The most a session the linked machine starts or prompts may do
    /// through session control: a session-control child's, one level
    /// deep, reaching the limit's folders alone, in no more permissive a
    /// mode than the limit's, and on this machine only, stamped with the
    /// linked machine as its origin, so the sessions it starts in turn
    /// stay within all of them too and never reach a third machine.
    pub(in crate::app::daemon_host) fn grant(&self) -> CallerContext {
        CallerContext {
            depth: 1,
            scope: Scope {
                origin: Some(self.peer.clone()),
                max_mode: Some(ModeCap(self.max_mode)),
                ..Scope::of(Access::Write, self.workspaces.clone())
            },
        }
    }

    /// The refusal of what the linked machine asked, for `why`.
    pub(in crate::app::daemon_host) fn refused(&self, why: impl std::fmt::Display) -> RpcError {
        RpcError::new(
            ErrorCode::NotForLinkedMachines,
            format!("{} may not call {} here: {why}", self.machine, self.call),
        )
    }

    /// Refuses `folder` unless it lies in the limit's folders, resolved
    /// through symlinks first, as a saved session's workspace may not be;
    /// one that does not resolve is refused too.
    pub(in crate::app::daemon_host) fn reach(&self, folder: &Path) -> Result<(), RpcError> {
        let Workspaces::Only(_) = &self.workspaces else {
            return Ok(());
        };
        let outside = || {
            self.refused(format!(
                "{} is outside the folders this machine lets it work in",
                folder.display()
            ))
        };
        let canonical = rho_other_agents::paths::canonicalize(folder).map_err(|_| outside())?;
        if self.workspaces.allows(&canonical) {
            Ok(())
        } else {
            Err(outside())
        }
    }

    /// Refuses `session` when it works outside the limit's folders, its
    /// workspace or a directory added to it, as a person here may have
    /// added, or runs in a more permissive mode than it allows, as after a
    /// person here raised it, or in one this rho cannot read.
    pub(super) fn admits(&self, session: &LoadedSession) -> Result<(), RpcError> {
        let options = session.feed.options();
        self.reach(&session.workspace)?;
        for added in &options.added_dirs {
            self.reach(added)?;
        }
        match mode_cap::above_cap(session, ModeCap(self.max_mode), mode_cap::THIS_MACHINE) {
            Some(why) => Err(self.refused(why)),
            None => Ok(()),
        }
    }

    /// [`Self::admits`], for a turn about to start on `session`, whose turn
    /// lock `turn` is. While a change queued on it may yet raise the mode
    /// the turn would run in, it is busy instead: a prompt sent again once
    /// the change is applied is admitted or refused as the mode then is.
    pub(super) fn admits_turn(
        &self,
        session: &LoadedSession,
        turn: &TurnSlot,
    ) -> Result<(), RpcError> {
        self.admits(session)?;
        mode_cap::settled_mode(session, turn)
    }
}

impl Sessions {
    /// The mode of work that the bot of a linked machine held to `limit`
    /// starts here. A session opens in the config's mode, or the most `limit`
    /// allows, and that machine can ask for a stricter one only.
    pub(in crate::app::daemon_host) async fn mode_of_linked_work(
        &self,
        limit: &SessionLimit,
    ) -> Result<PermissionMode, RpcError> {
        let config = config_for_new(self.settings()).await?;
        let opens_in = ModeCap(limit.max_mode).lower(ModeCap(config.permission_mode));
        // As that machine opens it, with no variables.
        let runs_auto = opens_in.allows(PermissionMode::Auto)
            && opens_in_auto(&config, &ClientEnvironment::default()).await?;
        Ok(Modes::mode_of_work(opens_in.0, runs_auto))
    }

    /// The most text a tool answers with on this machine.
    pub(in crate::app::daemon_host) fn max_output_bytes(&self) -> usize {
        self.settings().max_output_bytes()
    }

    /// Refuses a linked machine's call on session `id`, loaded or saved,
    /// when it works outside `limit`'s folders, without reopening it. An id
    /// nothing is saved under is `SessionNotFound`.
    pub(in crate::app::daemon_host) async fn reached_by(
        &self,
        id: &SessionId,
        limit: &SessionLimit,
    ) -> Result<(), RpcError> {
        if let Workspaces::Any = limit.workspaces {
            return Ok(());
        }
        let workspace = self.required_workspace(&parse_session(id)?).await?;
        limit.reach(&workspace)
    }
}
