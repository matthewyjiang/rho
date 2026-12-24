//! The order in which calls take a session: the protocol promises that
//! changes and turns take a session one at a time in the order the daemon
//! read their requests, yet a connection runs each call in its own task, so
//! a call read later may start first. [`SessionOrder`] lets the daemon hold
//! each such call back until those read before it took their place.

use std::{future::Future, pin::Pin};

use crate::SessionId;

/// A call that takes a session in turn, as the connection runs it in its
/// own task ([`SessionOrder::line_up`]).
pub type InTurnCall = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What lines up the calls that take a session one at a time, which
/// [`crate::Service::session_order`] hands out: `rho/session/prompt`,
/// `rho/session/configure`, and `rho/session/rewind`. Does nothing unless
/// overridden, so each call starts once its task runs.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol Service): pass the prompt, configure and rewind methods their place in the session's line, and remove SessionOrder::line_up's wrapping of the call future.
///
/// Those methods take only their params, so an implementor wraps each call
/// and hands it its place out of band.
pub trait SessionOrder: Send + Sync {
    /// Called in the connection's read loop for each call that takes
    /// `session` in turn, as the connection reads it and before the call
    /// starts, with the call; returns what the call's task runs. A daemon
    /// sees these in the order it read the calls, across its connections,
    /// so it can make each call wait for the ones read before it. It must
    /// return without waiting, and what it returns must run `call` to its
    /// end: the connection answers the request only then, and waits for
    /// it before it closes. Returns `call` unless overridden.
    fn line_up(&self, session: &SessionId, call: InTurnCall) -> InTurnCall {
        let _ = session;
        call
    }
}

/// What [`crate::Service::session_order`] hands out unless overridden: no
/// order beyond the tasks'.
impl SessionOrder for () {}
