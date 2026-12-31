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
pub use catalog::{
    agent_display_name, agent_display_name_on, builtin_definition, builtin_source,
    session_agent_runtime, AgentCatalog, AgentCatalogEntry, AgentCatalogError, AgentCatalogSources,
    AgentOrigin, BOT_AGENT_ID, DEFAULT_AGENT_ID, LEAD_AGENT_ID,
};
pub(crate) use catalog::{
    is_reserved_agent_id, session_engine, workflow_local_agents_root, AgentSource,
};
pub(crate) use check::check_agents;
pub(crate) use configured_model::{configured_model, configured_model_to_run, effective_rho_model};
pub(crate) use definition::{read_only_tools, AgentFingerprint, DevinAgentConfig, KiroAgentConfig};
pub use definition::{
    AgentCapabilities, AgentDefinition, AgentFingerprintParseError, AgentId, AgentRuntimeSpec,
    AntigravityAgentConfig, ClaudeAgentConfig, ClaudeToolPolicy, ModelPolicy, ModelSelection,
    SessionModel, StarterHears, ToolCapability, ToolCapabilitySet, ToolPolicy,
    BUILTIN_TOOL_CAPABILITIES,
};
pub use edit::{save_definition, SaveDefinitionError, ToolsAllToggle};
pub use files::{AgentFileError, UserAgentFile};
pub use internal::{carry_internal_agent_reasoning, ResolvedRhoModel, PROMPT_SUGGESTION_PROMPT};
pub(crate) use internal::{
    effective_internal_agent_reasoning, internal_definition, ADVISOR_PROMPT,
};
pub use on_runtime::{
    child_on_runtime, on_runtime, session_runtimes, CannotRun, CannotRunOn, OnRuntime, OwnNames,
    RhoTools, SessionAge, StandIn,
};
pub(crate) use one_shot::*;
pub use parser::{parse_definition, parse_tools_list_text};
pub use rho_providers::reasoning::ReasoningLevel;
pub(crate) use serializer::serialize_definition;
pub(crate) use served::is_file_or_shell;
pub use served::{antigravity_reach, claude_reach, scripts_only, served_within, Reach};

#[cfg(test)]
use internal::internal_definitions;
#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
