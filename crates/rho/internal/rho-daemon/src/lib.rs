//! Rho's live daemon: its API over the local socket and the network, the
//! sessions it runs, and the machines linked with it.

// Nested startup futures have exceeded rustc's default 128-query layout limit.
#![recursion_limit = "256"]

pub mod app;
pub mod daemon_install;
pub mod installation;
pub mod logging;
pub mod tools;
pub mod update;
pub mod usage;
pub mod usage_limits;
mod usage_limits_cache;
