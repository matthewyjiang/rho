//! What a linked machine may do to a session here ([`SessionLimit`]),
//! which its calls are held to (`daemon_host::mesh::linked`): the session
//! must work in one of its folders, and a session it prompts, steers or
//! answers must run in no more permissive a mode than its grant allows
//! ([`Sessions::prompt_within`] and the like).

use std::path::Path;

use rho_protocol::{ErrorCode, MessageOrigin, RpcError, SessionId};

use super::{hold::Hold, reopen::parse_session, LoadedSession, Sessions, TurnSlot};
use crate::{
    app::mesh::addressed::Addressed,
    caller_context::{Access, CallerContext, ModeCap, Scope, Workspaces},
    permission::PermissionMode,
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

    /// Whether `mode` is one the limit lets a session it drives run in.
    pub(in crate::app::daemon_host) fn allows_mode(&self, mode: PermissionMode) -> bool {
        mode.restrictiveness_rank() <= self.max_mode.restrictiveness_rank()
    }

    /// Who wrote the message a prompt or steer within the limit sends: the
    /// linked machine's session that sent it, if it named one.
    pub(in crate::app::daemon_host) fn written_by(&self) -> Option<MessageOrigin> {
        match self.sender.as_ref()? {
            Addressed::There(address) => Some(MessageOrigin::remote_session(
                address.clone(),
                &self.machine,
            )),
            // An address naming this daemon is no linked machine's session.
            Addressed::Here(_) => None,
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
        let canonical = crate::paths::canonicalize(folder).map_err(|_| outside())?;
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
        let current = options.permission_mode.current;
        match PermissionMode::try_from(current) {
            Ok(mode) if self.allows_mode(mode) => Ok(()),
            Ok(mode) => Err(self.refused(format!(
                "session {} runs in {}, more permissive than the {} this machine allows it",
                session.id,
                mode.as_str(),
                self.max_mode.as_str()
            ))),
            Err(_) => Err(self.refused(format!(
                "session {} runs in a permission mode this rho does not know",
                session.id
            ))),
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
        match turn.hold {
            Some(Hold::Configuring(_)) => Err(RpcError::new(
                ErrorCode::SessionBusy,
                format!(
                    "a change to session {}'s settings is under way; prompt again once it is applied",
                    session.id
                ),
            )),
            Some(Hold::Deleting) | None => Ok(()),
        }
    }
}

impl Sessions {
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
