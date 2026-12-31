//! The grant a request brings a session, which the daemon holds on the
//! session's job (#1780): what the session's turn may do through session
//! control (`rho_sessions::caller_context`).
//!
//! A request names its grant, as the session-control core's do, or leaves it
//! to its client's environment, as a person's `rho run --detach` inside a
//! session's shell does. Either way the daemon decides the grant once,
//! records it, and writes the session's `RHO_SESSION_*` variables from it,
//! when it opens or reopens the session and when a prompt starts a turn, so
//! the record and what the session's processes see never differ.
//!
//! A session that opens under a limit, as every session an agent starts
//! through session control does, is held to the grant it opened with
//! (#1796), itself no more than its parent's turn could give: its job keeps
//! that as the limit of every later grant, so a prompt from a person, or
//! from a session with more, cannot widen it. A session that opens without
//! one, as a person's does, has no limit, and each prompt scopes it anew.
//!
//! The depth a session's turns run at is where it sits among the sessions
//! that started it, fixed when it opens: the limit's, or 0 without one. A
//! later grant only narrows the scope, so a prompt from a session deeper in
//! the tree, as from one the session started, never moves it deeper.

use rho_protocol::{ClientEnvironment, ErrorCode, RpcError, SessionGrant, SessionSetup};

use super::{open::session_environment, LoadedSession};
use rho_other_agents::{ambient::Ambient, client_variables};
use rho_sessions::{
    caller_context::{CallerContext, ENV_NAMES},
    hooks::{Presence, Watch},
    workspace::{HooksSaid, ProjectTrust, ProjectTrusts},
};

/// The grant a request asks for: the one it names, else the one its
/// client's `environment` carries. A grant the environment carries
/// malformed is invalid params, never the unlimited default.
pub(super) fn asked(
    named: Option<SessionGrant>,
    environment: &ClientEnvironment,
) -> Result<CallerContext, RpcError> {
    match named {
        Some(grant) => Ok(grant.into()),
        None => CallerContext::from_env(|name| {
            client_variables::find(environment.iter(), name).map(Into::into)
        })
        .map_err(|error| RpcError::new(ErrorCode::InvalidParams, format!("{error:#}"))),
    }
}

/// The grant a new session opens with when its request asks for `asked`:
/// `asked`, and when another session's turn starts it, no more than a
/// session started under `parents`, the grant of the job writing that
/// session, may have (#1796). A session with no parent, or with one no job
/// of the daemon writes, has no record to hold it to and opens with what
/// was asked.
///
/// `parents` is the grant of the parent's turn under way, or of its last
/// one under this daemon when it runs elsewhere now, which can only make
/// the new session's grant less.
pub(super) fn opening(asked: CallerContext, parents: Option<&CallerContext>) -> CallerContext {
    match parents {
        Some(parents) => asked.within(&parents.child()),
        None => asked,
    }
}

/// `environment` carrying `grant`: its variables, with the grant's in place
/// of any it had.
pub(super) fn carrying(grant: &CallerContext, environment: &Ambient) -> Ambient {
    environment.edited(|variables| {
        for name in ENV_NAMES {
            variables.remove(name);
        }
        // A grant without limits is carried by no variable.
        if !grant.is_root() {
            for (name, value) in grant.env() {
                variables.insert(name.to_owned(), value);
            }
        }
    })
}

/// What a request brings for the session it names, which applies only when
/// that request opens the session: a new session, or a saved one it
/// reopens. A session the daemon has loaded keeps what it opened with, so a
/// request for it leaves this unused.
pub(super) struct OpenWith {
    /// The environment the session's children start in.
    pub(super) environment: Ambient,
    /// What it says of the project's hooks, which `environment` alone does
    /// not tell.
    pub(super) hooks: HooksSaid,
    /// The client's choices for the session.
    pub(super) setup: SessionSetup,
    /// Who sees what hooks the session misses.
    pub(super) watch: Watch,
    /// What a turn the request starts may do through session control, which
    /// `environment` carries too (see [`carrying`]).
    pub(super) grant: CallerContext,
}

impl OpenWith {
    /// What a request with `environment` and `setup` brings a session it
    /// runs under `grant`: the client's variables, with the grant's in place
    /// of any the client's carry.
    pub(super) fn under(
        grant: CallerContext,
        environment: &ClientEnvironment,
        setup: SessionSetup,
    ) -> Result<Self, RpcError> {
        // A person's client sends no limit; what starts a session under one
        // says who watches it ([`Self::watched_like`]).
        let presence = match grant.is_root() {
            true => Presence::PersonThere,
            false => Presence::NobodyThere,
        };
        Ok(Self {
            watch: Watch::new(presence),
            environment: carrying(&grant, &session_environment(environment)?),
            hooks: HooksSaid::of(environment),
            setup,
            grant,
        })
    }

    /// What this request brings a session it reopens whose job gave it
    /// `grant` instead of the one it asked for.
    pub(super) fn granted(&self, grant: CallerContext) -> Self {
        Self {
            environment: carrying(&grant, &self.environment),
            hooks: self.hooks,
            setup: self.setup.clone(),
            watch: self.watch.clone(),
            grant,
        }
    }

    /// This, for a session that `starter` starts or prompts: watched as that
    /// one is, or by nobody when it is not loaded here.
    pub(super) fn watched_like(self, starter: Option<&LoadedSession>) -> Self {
        let watch = starter.map_or_else(
            || Watch::new(Presence::NobodyThere),
            |starter| starter.environment.watch().of_started(),
        );
        Self { watch, ..self }
    }

    /// This, for a fork of `source`, which is told what the fork misses too.
    pub(super) fn told_in(self, source: &LoadedSession) -> Self {
        let presence = self.watch.presence();
        let watch = source.environment.watch().of_started().reopened(presence);
        Self { watch, ..self }
    }

    /// What open `session` ran its last turn with, under `grant`, for a turn
    /// that no client's request starts, or to open it again as it is.
    pub(super) fn of_open(session: &LoadedSession, grant: CallerContext) -> Self {
        Self {
            environment: session.environment.current(),
            hooks: session.environment.hooks_said(),
            setup: session.setup.clone(),
            watch: session.environment.watch().clone(),
            grant,
        }
    }

    /// This, kept for a session that is not loaded: it runs nothing, so it
    /// misses no hook.
    pub(super) fn unloaded(self) -> Self {
        let watch = self.watch.reopened(Presence::NobodyThere);
        Self { watch, ..self }
    }

    /// This, for a session the daemon opens again itself: with exactly
    /// `trusts`, what is left of the trust it `had`, whatever its environment
    /// grants and the settings say, and nobody there. Hooks trust withheld
    /// before still is.
    pub(super) fn holding(self, had: ProjectTrusts, trusts: ProjectTrusts) -> Self {
        let withheld = had.hooks.is_trusted() || self.hooks == HooksSaid::Withheld;
        Self {
            environment: self
                .environment
                .edited(|variables| trusts.set_in(variables)),
            hooks: match trusts.hooks {
                ProjectTrust::Untrusted if withheld => HooksSaid::Withheld,
                hooks => HooksSaid::Trust(hooks),
            },
            watch: self.watch.reopened(Presence::NobodyThere),
            ..self
        }
    }
}

#[cfg(test)]
#[path = "grant_tests.rs"]
mod tests;
