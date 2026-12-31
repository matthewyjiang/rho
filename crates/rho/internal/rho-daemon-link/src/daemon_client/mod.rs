//! Mechanics the rho daemon's clients (`rho acp`, `rho attach`, and the
//! TUI's daemon sessions, `tui::daemon_session`) share: the
//! connection and its notification router ([`Daemon`]), a client's place
//! in a session's event stream ([`StreamPosition`]), and telling the daemon
//! the person saw a session ([`mark_seen`]).
//!
//! What a client does with a session's events (ACP updates, `rho attach`'s
//! output and exit) stays with that client. Each tells the turn it follows
//! from any other by the turn's id, which the daemon answers a prompt with
//! and puts on the turn's states and its end (#1777).

mod connection;
mod position;
mod seen;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use connection::{Daemon, DaemonError, Link, LoginEvent, Routed, SessionRoute, SettingsChange};
pub use position::{Part, StreamPosition};
pub use seen::mark_seen;
