//! Portable agent definitions and deterministic catalog discovery.
//!
//! Definitions contain only semantic policy. Origin and source paths remain
//! catalog metadata and do not affect semantic fingerprints.

mod access;
mod advertisement;
mod authorize;
mod catalog;
mod check;
pub mod configured_model;
mod definition;
mod edit;
mod files;
mod internal;
mod on_runtime;
mod one_shot;
mod parser;
mod serializer;
mod served;

pub use access::AgentAccess;
pub(crate) use advertisement::{AdvertisedAgents, AdvertisedChange};
pub use authorize::authorize_existing_agent_file;
pub use catalog::*;
pub(crate) use check::check_agents;
pub(crate) use configured_model::{configured_model, configured_model_to_run, effective_rho_model};
pub use definition::*;
pub use edit::{save_definition, SaveDefinitionError, ToolsAllToggle};
pub use files::{AgentFileError, UserAgentFile};
pub use internal::*;
pub use on_runtime::{
    on_runtime, session_runtimes, CannotRun, CannotRunOn, ClaudeNames, OnRuntime, RhoTools,
    SessionAge,
};
pub(crate) use one_shot::*;
pub use parser::{parse_definition, parse_tools_list_text};
pub use rho_providers::reasoning::ReasoningLevel;
pub(crate) use serializer::serialize_definition;
pub use served::{antigravity_reach, claude_reach, served_within, Reach};

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
