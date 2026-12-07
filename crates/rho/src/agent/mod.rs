//! Portable agent definitions and deterministic catalog discovery.
//!
//! Definitions contain only semantic policy. Origin and source paths remain
//! catalog metadata and do not affect semantic fingerprints.

mod access;
mod advertisement;
mod antigravity_tools;
mod authorize;
mod catalog;
mod check;
pub(crate) mod configured_model;
mod definition;
mod edit;
mod files;
mod internal;
mod one_shot;
mod parser;
mod serializer;

pub(crate) use access::AgentAccess;
pub(crate) use advertisement::{AdvertisedAgents, AdvertisedChange};
pub(crate) use antigravity_tools::*;
pub(crate) use authorize::authorize_existing_agent_file;
pub(crate) use catalog::*;
pub(crate) use check::check_agents;
pub(crate) use configured_model::{configured_model, effective_rho_model};
pub(crate) use definition::*;
pub(crate) use edit::{save_definition, SaveDefinitionError, ToolsAllToggle};
pub(crate) use files::{AgentFileError, UserAgentFile};
pub(crate) use internal::*;
pub(crate) use one_shot::*;
pub(crate) use parser::{parse_definition, parse_tools_list_text};
pub(crate) use rho_providers::reasoning::ReasoningLevel;
pub(crate) use serializer::serialize_definition;

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
