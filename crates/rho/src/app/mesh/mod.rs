//! Machines: this daemon as one of a person's linked rho daemons
//! (`rho/mesh/*`, `docs/mesh.md`): its own identity (`identity.rs`), which
//! every hello and status names, how it names a session here or on another
//! machine (`addressed.rs`), the machines linked with it (`store.rs`), what
//! each may do here (`grants.rs`), linking with another (`link.rs`),
//! keeping each link up (`supervisor.rs`) by dialing the other's bridge
//! (`dial.rs`), each step of reaching a bridge bounded (`dial_budget.rs`),
//! and routing each connection's session notifications (`routes.rs`), and
//! what session control reaches other machines with (`reach.rs`), the
//! sessions it started there among it (`children.rs`).
//! How a turn of a session here tells a session there how it ended: the
//! notices and commands this machine owes each machine (`outbox.rs`), the
//! notices it was told (`received.rs`), and the turns there its sessions
//! still expect to hear of (`expected.rs`). Whether this machine accepts a
//! device or a machine a linked machine vouches for (`vouch.rs`).

pub(crate) mod addressed;
pub(crate) mod children;
mod dial;
pub(crate) mod dial_budget;
pub(crate) mod expected;
pub(super) mod grants;
pub(super) mod identity;
pub(super) mod link;
pub(crate) mod outbox;
pub(crate) mod peer_command;
pub(super) mod power;
pub(crate) mod reach;
pub(crate) mod received;
pub(crate) mod routes;
pub(super) mod state_file;
pub(super) mod store;
pub(crate) mod supervisor;
pub(crate) mod vouch;
