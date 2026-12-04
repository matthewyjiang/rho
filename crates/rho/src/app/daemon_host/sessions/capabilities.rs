//! What a loaded session's engine can do, as one table: the capabilities
//! clients read in [`wire::SessionEvent::Engine`] and the refusals the
//! daemon answers a request for one with
//! ([`wire::ErrorCode::EngineUnsupported`]) both come from
//! [`unavailable`], so what a session advertises and what it refuses
//! cannot disagree.
//!
//! Rho's own loop does everything but switch runtime, which no session
//! does. An agent of another runtime keeps its own conversation, tools and
//! context, so rho can do none of what needs them (see `acp_turns.rs`); it
//! takes image attachments, unless its adapter said it takes no images,
//! and a model of its own runtime and a permission mode from its next turn
//! on.

use rho_protocol::{self as wire, ErrorCode, RpcError, SessionCapability};

use crate::{acp_runtime::adapters::AdapterFacts, agent::AgentRuntime};

/// Every capability the daemon knows, in the order clients get them.
const ALL: [SessionCapability; 16] = [
    SessionCapability::Rewind,
    SessionCapability::Fork,
    SessionCapability::SideChat,
    SessionCapability::Compact,
    SessionCapability::SwitchModel,
    SessionCapability::ModelSettings,
    SessionCapability::PermissionMode,
    SessionCapability::AddDirectory,
    SessionCapability::AddContext,
    SessionCapability::Delegation,
    SessionCapability::McpReload,
    SessionCapability::Hooks,
    SessionCapability::ContextReports,
    SessionCapability::Attachments,
    SessionCapability::Steer,
    SessionCapability::SwitchRuntime,
];

/// Why a session `engine` runs cannot do `capability`, for a person;
/// `None` when it can. One row per runtime and capability, so a runtime
/// that comes to do one changes its row alone. `adapter` is what the
/// session's ACP adapter said, once this daemon ran it.
pub(super) fn unavailable(
    engine: AgentRuntime,
    adapter: Option<AdapterFacts>,
    capability: SessionCapability,
) -> Option<String> {
    use AgentRuntime::{Antigravity, ClaudeCli, Rho};
    use SessionCapability as Can;
    let agent = engine.display_name();
    let reason = match (engine, capability) {
        // No session switches runtime.
        (_, Can::SwitchRuntime) => "a session's runtime is fixed once it opens".to_owned(),
        (Rho, _) => return None,
        (ClaudeCli | Antigravity, Can::Rewind) => {
            format!("{agent} keeps this conversation, so rho can't rewind it or show its tree")
        }
        (ClaudeCli | Antigravity, Can::Fork) => {
            format!("{agent} keeps this conversation, so rho can't fork it from an earlier message")
        }
        (ClaudeCli | Antigravity, Can::SideChat) => {
            format!("{agent} keeps this conversation, so rho can't open a side chat on it")
        }
        (ClaudeCli | Antigravity, Can::Compact) => format!("{agent} compacts its own context"),
        (ClaudeCli | Antigravity, Can::Attachments)
            if adapter.is_some_and(|adapter| !adapter.images) =>
        {
            format!("{agent}'s ACP adapter takes no images: its initialize does not advertise them")
        }
        // SwitchModel and PermissionMode apply from the next turn, whose
        // process starts on them; Attachments travel as ACP image content blocks.
        (ClaudeCli | Antigravity, Can::SwitchModel | Can::PermissionMode | Can::Attachments) => {
            return None
        }
        (ClaudeCli | Antigravity, Can::ModelSettings) => {
            format!("{agent} sets its model's reasoning itself")
        }
        (ClaudeCli | Antigravity, Can::AddDirectory) => {
            format!("{agent} reaches only the directories it opened with")
        }
        (ClaudeCli | Antigravity, Can::AddContext) => {
            format!("{agent} reads only what its prompts say")
        }
        (ClaudeCli | Antigravity, Can::Delegation) => {
            format!("{agent} can't start rho's subagents or sessions")
        }
        (ClaudeCli | Antigravity, Can::McpReload) => format!("{agent} runs its own MCP servers"),
        (ClaudeCli | Antigravity, Can::Hooks) => format!("rho's hooks don't run inside {agent}"),
        (ClaudeCli | Antigravity, Can::ContextReports) => {
            format!("{agent} keeps its own context, which rho can't report on")
        }
        (ClaudeCli | Antigravity, Can::Steer) => {
            format!("{agent} takes a message only between its turns")
        }
        // `Unknown`, which this daemon never asks about.
        (ClaudeCli | Antigravity, _) => format!("{agent} can't do that"),
    };
    Some(reason)
}

/// What the ACP adapter a session `runtime` runs, found on the `PATH` of
/// `environment` as its turns find it, said once this daemon ran it; `None`
/// for rho's own loop.
pub(super) fn adapter(
    runtime: AgentRuntime,
    environment: &crate::session_environment::SessionEnvironment,
) -> Option<AdapterFacts> {
    let ambient = environment.current();
    let executable = match runtime {
        AgentRuntime::Rho => return None,
        AgentRuntime::ClaudeCli => crate::claude_runtime::executable::resolve(&ambient).ok()?,
        AgentRuntime::Antigravity => {
            crate::antigravity_runtime::executable::resolve(&ambient).ok()?
        }
    };
    crate::acp_runtime::adapters::ADAPTERS.known(executable.path())
}

/// What a session `engine` runs tells its clients it can do: every
/// capability, each it cannot with why.
pub(super) fn engine_event(
    engine: AgentRuntime,
    adapter: Option<AdapterFacts>,
) -> wire::SessionEvent {
    wire::SessionEvent::Engine {
        engine: engine.into(),
        capabilities: ALL
            .into_iter()
            .map(|capability| {
                wire::SessionCapabilityStatus::new(
                    capability,
                    unavailable(engine, adapter, capability),
                )
            })
            .collect(),
    }
}

/// `Ok` when a session `engine` runs can do `capability`, else the typed
/// refusal, which names the capability and says why.
pub(super) fn require(
    engine: AgentRuntime,
    adapter: Option<AdapterFacts>,
    capability: SessionCapability,
) -> Result<(), RpcError> {
    match unavailable(engine, adapter, capability) {
        None => Ok(()),
        Some(reason) => Err(refusal(engine, capability, reason)),
    }
}

/// The refusal of `capability` for a session `engine` runs, which only
/// Rho's own loop serves: the table's reason, which it must have.
pub(super) fn rho_only(engine: AgentRuntime, capability: SessionCapability) -> RpcError {
    let reason = unavailable(engine, /*adapter*/ None, capability);
    debug_assert!(
        reason.is_some(),
        "{capability:?} is advertised for a {} session, yet only rho's loop serves it",
        engine.as_str()
    );
    let reason = reason.unwrap_or_else(|| format!("{} can't do that", engine.display_name()));
    refusal(engine, capability, reason)
}

fn refusal(engine: AgentRuntime, capability: SessionCapability, reason: String) -> RpcError {
    let data = serde_json::to_value(wire::EngineUnsupported::new(capability, engine.into()))
        .expect("an engine refusal serializes");
    RpcError::new(ErrorCode::EngineUnsupported, reason).with_data(data)
}
