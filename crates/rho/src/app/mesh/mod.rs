//! Machines: this daemon as one of a person's linked rho daemons
//! (`rho/mesh/*`, `docs/mesh.md`): its own identity (`identity.rs`), which
//! every hello and status names, how it names a session here or on another
//! machine (`addressed.rs`), the machines linked with it (`store.rs`), what
//! each may do here (`grants.rs`), linking with another (`link.rs`), and
//! keeping each link up (`supervisor.rs`) by dialing the other's bridge
//! (`dial.rs`).

pub(crate) mod addressed;
mod dial;
pub(super) mod grants;
pub(super) mod identity;
pub(super) mod link;
pub(super) mod store;
pub(crate) mod supervisor;
