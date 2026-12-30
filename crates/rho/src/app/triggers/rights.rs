//! What an agent may do with triggers that send beyond its own session.
//! [`super::Triggers`] holds an agent to it that adds, changes, pauses or
//! resumes one, and the `trigger` tool asks before a person is asked to
//! approve a call.

use rho_protocol::{ClientEnvironment, SessionId, Trigger, TriggerTarget};

use super::record::{By, Refused};
use crate::session::command::Action;
use crate::{
    app::session_control::{Caller, Limits},
    caller_context::{CallerContext, Scope},
};
use rho_other_agents::{grant_limits::ModeCap, permission::PermissionMode};

/// What a session's agent may do, as the daemon holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rights {
    pub(crate) session: SessionId,
    /// What its latest turn runs, or ran, under.
    pub(crate) grant: CallerContext,
    /// `behavior.max_session_depth`.
    pub(crate) max_depth: u32,
    /// The mode the session is in, or was last in, and the most permissive
    /// one of the new sessions that a trigger it adds opens.
    pub(crate) mode: ModeCap,
}

/// What an agent does to a trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// Has it run: adds, changes, resumes or runs it.
    Run,
    /// Pauses or removes it. Nothing starts, so its folder may be gone and
    /// the nesting depth doesn't count.
    End,
}

/// Whether `by` may save `trigger` with the daily limit it names, if any.
pub(super) fn permit_limit(by: By<'_>, trigger: &Trigger) -> Result<(), Refused> {
    match by {
        By::Agent(_) if trigger.daily_limit.is_some() => Err(Refused::PersonSetsLimit),
        By::Agent(_) | By::Person => Ok(()),
    }
}

impl Rights {
    /// Whether the session's agent may have a trigger open sessions in `mode`:
    /// not in one more permissive than its own, nor than its grant lets it
    /// start, which it may be above once a person raised its mode.
    pub(super) fn permit_mode(&self, mode: rho_protocol::PermissionMode) -> Result<(), Refused> {
        let asked = PermissionMode::try_from(mode).map_err(|_| Refused::UnknownMode)?;
        let limits = self.grant.scope.max_mode.into_iter();
        let most = limits.fold(self.mode, ModeCap::lower);
        match most.allows(asked) {
            true => Ok(()),
            false => Err(Refused::LooserMode {
                session: most.0,
                asked,
            }),
        }
    }

    /// Whether the session may `act` on a trigger that sends to `target`:
    /// what starting or prompting a session needs. A prompt runs under its
    /// sender's grant, which a trigger's run can't carry, so a session with
    /// less than a full one sends to no other.
    pub(super) fn permit(&self, act: Act, target: &TriggerTarget) -> Result<(), Refused> {
        let path = match target {
            TriggerTarget::Session { session } if *session == self.session => return Ok(()),
            TriggerTarget::Session { .. } if self.grant.scope == Scope::FULL => return Ok(()),
            TriggerTarget::Session { .. } => return Err(Refused::OwnSessionOnly),
            TriggerTarget::Workspace { path } => path,
            _ => return Err(Refused::UnknownKind),
        };
        let limits = Limits {
            max_depth: self.max_depth,
            ..Limits::NONE
        };
        let caller = Caller::session(
            self.session.clone(),
            &self.grant,
            ClientEnvironment::default(),
            limits,
        );
        caller.grant.permit(Action::New)?;
        let folder = rho_other_agents::paths::canonicalize(path).unwrap_or_else(|_| path.clone());
        caller.grant.reach(&folder)?;
        match act {
            Act::Run => Ok(caller.check_depth()?),
            Act::End => Ok(()),
        }
    }
}
