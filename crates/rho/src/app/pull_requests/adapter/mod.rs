//! Forge adapters: programs a person wrote to connect a forge rho doesn't
//! know, such as Gitea or GitLab, by the format of
//! [`rho_protocol::forge_adapter`] (`docs/integrations/forge-adapters.md`).
//!
//! - [`run`]: finds the program and runs one verb of it.
//! - [`answer`]: its answers as the pull request service's model.
//! - [`custom`]: its custom actions as clients get them for one pull
//!   request.
//! - [`links`]: the references it claims, which its `resolve` reads.
//! - [`external`]: [`ExternalForge`], the daemon's forge for a host whose
//!   entry in `[forges]` has a `command`.
//!
//! `rho forge check` (`app/forge_cli`) runs an adapter through [`run`] too,
//! so it finds what the daemon would.

pub(crate) mod answer;
mod custom;
mod external;
mod links;
pub(crate) mod run;

pub(crate) use external::{Claim, ExternalForge, Look, SLOW_FAILURE};
pub(crate) use links::{too_long, web_host, Links};

#[cfg(all(test, unix))]
#[path = "adapter_tests.rs"]
mod tests;
