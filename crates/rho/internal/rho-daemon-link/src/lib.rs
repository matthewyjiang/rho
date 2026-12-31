//! Local daemon transport and shared client operations.

pub mod daemon;
pub mod daemon_client;
pub mod daemon_connect;
mod daemon_spawner;
pub mod login_wire;
pub mod machines_client;
pub mod machines_sync;
pub mod release_lookup;
pub mod scoop;
pub mod version;
