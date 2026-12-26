//! What an agent may do with triggers that send beyond its own session,
//! whichever way it asks: the `trigger` tool, before a person is asked to
//! approve the call, or `rho triggers` in its shell. [`super::Triggers`]
//! holds every request of an agent's to it.

use rho_protocol::{ClientEnvironment, SessionId, Trigger, TriggerTarget};

use super::record::{By, Refused};
use crate::{
    app::session_control::{Action, Caller, Limits},
    caller_context::{CallerContext, Scope},
};

/// A session's rights over others, as the daemon holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rights {
    /// What its latest turn runs, or ran, under.
    pub(crate) grant: CallerContext,
    /// `behavior.max_session_depth`.
    pub(crate) max_depth: u32,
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
    /// Whether `session`, which has these rights, may `act` on a trigger
    /// that sends to `target`: what starting or prompting a session needs. A
    /// prompt runs under its sender's grant, which a trigger's run can't
    /// carry, so a session with less than a full one sends to no other.
    pub(super) fn permit(
        &self,
        session: &SessionId,
        act: Act,
        target: &TriggerTarget,
    ) -> Result<(), Refused> {
        let path = match target {
            TriggerTarget::Session { session: to } if to == session => return Ok(()),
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
            session.clone(),
            &self.grant,
            ClientEnvironment::default(),
            limits,
        );
        caller.grant.permit(Action::New)?;
        let folder = crate::paths::canonicalize(path).unwrap_or_else(|_| path.clone());
        caller.grant.reach(&folder)?;
        match act {
            Act::Run => Ok(caller.check_depth()?),
            Act::End => Ok(()),
        }
    }
}
