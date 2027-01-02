//! What connects a forge rho doesn't know by itself: a `.star` file, or an
//! adapter program a person wrote. Both answer the same questions with the
//! same JSON, [`rho_protocol::forge_adapter`]
//! (`docs/integrations/forge-adapters.md`).
//!
//! - `forge`: `ScriptForge`, the daemon's forge for such a host.
//! - [`call`]: one question to it, and why it may get no answer.
//! - [`host`]: a `.star` file, and the ones that ship with rho.
//! - `program`: an adapter program of `[forges]`, until Rho 4.0.
//! - [`answer`]: the answers as the pull request service's model.
//! - `custom`: its custom actions as clients get them for one pull
//!   request.
//! - `links`: the references it claims, which its `resolve` reads.
//!
//! `rho forge check` (`app/forge_cli`) asks through [`call`] too, so it finds
//! what the daemon would.

pub mod answer;
pub mod call;
mod custom;
mod forge;
pub mod host;
mod links;
mod program;

pub(crate) use forge::{Claim, Look, ScriptForge, SLOW_FAILURE};
pub use links::{too_long, web_host, Links};

#[cfg(all(test, unix))]
#[path = "adapter_tests.rs"]
mod tests;
