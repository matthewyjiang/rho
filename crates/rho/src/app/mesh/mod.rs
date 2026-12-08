//! Machines: this daemon as one of a person's linked rho daemons
//! (`rho/mesh/*`, `docs/mesh.md`): its own identity (`identity.rs`), which
//! every hello and status names, how it names a session here or on another
//! machine (`addressed.rs`), the machines linked with it (`store.rs`), what
//! each may do here (`grants.rs`), linking with another (`link.rs`),
//! keeping each link up (`supervisor.rs`) by dialing the other's bridge
//! (`dial.rs`) and routing each connection's session notifications
//! (`routes.rs`), and what session control reaches other machines with
//! (`reach.rs`), the sessions it started there among it (`children.rs`).

pub(crate) mod addressed;
pub(crate) mod children;
mod dial;
pub(super) mod grants;
pub(super) mod identity;
pub(super) mod link;
pub(super) mod overlay;
pub(super) mod power;
pub(crate) mod reach;
pub(crate) mod routes;
pub(super) mod store;
pub(crate) mod supervisor;
