//! What a loaded session's engine can do, as one table: the capabilities
//! clients read in [`wire::SessionEvent::Engine`] and the refusals the
//! daemon answers a request for one with
//! ([`wire::ErrorCode::EngineUnsupported`]) both come from
//! [`unavailable`], so what a session advertises and what it refuses
//! cannot disagree.
//!
//! Rho's own loop does everything, a switch to another runtime's agent
//! included (see `runtime_switch.rs`). An agent of another runtime keeps
//! its own conversation, tools and context, so rho can do none of what
//! needs them (see `acp_turns.rs`), and only Claude Code hands its session
//! back to Rho's loop; on Claude Code, the one of them that runs rho's own agents, it
//! takes what the sessions it starts open with, and any takes image
//! attachments, unless its adapter said it takes no images, steers once its
//! adapter answered ACP v2 (on Antigravity and Kiro, always), a model of its own runtime and a permission mode
//! from its next turn on, and its runtime options until its first turn
//! starts.

use std::sync::atomic::Ordering;

use rho_protocol::{self as wire, ErrorCode, RpcError, SessionCapability};

use super::{super::runtimes, LoadedSession};
use rho_other_agents::{
    acp_runtime::{adapters::AdapterFacts, policy::AcpProtocol},
    agent_runtime::AgentRuntime,
};

/// What runs a session: its runtime, for an ACP runtime what its adapter
/// said, once this daemon ran it, and whether a turn of it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SessionEngine {
    pub(super) runtime: AgentRuntime,
    pub(super) adapter: Option<AdapterFacts>,
    pub(super) turn_started: bool,
}

impl From<AgentRuntime> for SessionEngine {
    fn from(runtime: AgentRuntime) -> Self {
        Self {
            runtime,
            adapter: None,
            turn_started: false,
        }
    }
}

impl LoadedSession {
    /// `Ok` when what runs the session can do `capability`, else the typed
    /// refusal, decided without waiting for the turn under way.
    pub(super) fn require(&self, capability: SessionCapability) -> Result<(), RpcError> {
        require(self.engine(), capability)
    }

    /// What runs the session, with what its adapter said as far as this
    /// daemon knows now, which the session's clients are told of.
    pub(super) fn engine(&self) -> SessionEngine {
        let ambient = self.environment.current();
        let adapter = runtimes::adapter(self.runtime, &ambient);
        let engine = SessionEngine {
            runtime: self.runtime,
            adapter,
            turn_started: self.turn_started.load(Ordering::Acquire),
        };
        self.feed.update_engine(engine);
        engine
    }

    /// Notes that a turn of the session an agent runs started its agent's
    /// work, so its runtime options no longer change. Its clients hear of
    /// it as the turn's run reports its adapter ([`Self::engine`]).
    pub(super) fn mark_turn_started(&self) {
        self.turn_started.store(true, Ordering::Release);
    }
}

/// Every capability the daemon knows, in the order clients get them.
const ALL: [SessionCapability; 17] = [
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
    SessionCapability::RuntimeOptions,
];

/// Why a session `engine` runs cannot do `capability`, for a person;
/// `None` when it can. Every runtime but Rho's loop shares one row per
/// capability, so a runtime that comes to do one gets its own row first.
pub(super) fn unavailable(engine: SessionEngine, capability: SessionCapability) -> Option<String> {
    use SessionCapability as Can;
    let SessionEngine {
        runtime,
        adapter,
        turn_started,
    } = engine;
    match (runtime, capability) {
        (AgentRuntime::Rho, Can::RuntimeOptions) => {
            return Some("rho's own loop takes no runtime options".to_owned())
        }
        // Rho's loop hands a session off to an agent of another runtime, and
        // Claude Code hands one back (`runtime_switch.rs`).
        (AgentRuntime::Rho, _) | (AgentRuntime::ClaudeCli, Can::SwitchRuntime) => return None,
        // Kiro's own steering, and agy's second prompt, which every build
        // rho runs takes.
        (AgentRuntime::Kiro | AgentRuntime::Antigravity, Can::Steer) => return None,
        (
            AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro,
            _,
        ) => {}
    }
    let agent = runtime.display_name();
    let keeps_conversation =
        |so: &str| format!("{agent} keeps this conversation, so rho can't {so}");
    let reason = match capability {
        Can::SwitchRuntime => format!("{agent} can't hand the session to another runtime yet"),
        Can::Rewind => keeps_conversation("rewind it or show its tree"),
        Can::Fork => keeps_conversation("fork it from an earlier message"),
        Can::SideChat => keeps_conversation("open a side chat on it"),
        Can::Compact => format!("{agent} compacts its own context"),
        Can::Attachments if adapter.is_some_and(|adapter| !adapter.images) => {
            format!("{agent}'s ACP adapter takes no images: its initialize does not advertise them")
        }
        // SwitchModel and PermissionMode apply from the next turn, whose
        // process starts on them; Attachments travel as ACP image content
        // blocks.
        Can::SwitchModel | Can::PermissionMode | Can::Attachments => return None,
        Can::ModelSettings => format!("{agent} sets its model's reasoning itself"),
        Can::AddDirectory => format!("{agent} reaches only the directories it opened with"),
        Can::AddContext => format!("{agent} reads only what its prompts say"),
        // Its agent starts them through the tools rho serves it, and may be
        // one of rho's that leads others.
        Can::Delegation if runtime == AgentRuntime::ClaudeCli => return None,
        Can::Delegation => format!("{agent} can't start rho's subagents or sessions"),
        Can::McpReload if runtime == AgentRuntime::Devin => {
            format!("{agent} runs its own MCP servers")
        }
        Can::McpReload => {
            format!(
                "a session on {agent} starts its MCP servers only as it opens; to apply a change, leave the session for about two minutes, so that it unloads, then open it again"
            )
        }
        Can::Hooks => format!("rho's hooks don't run inside {agent}"),
        Can::ContextReports => format!("{agent} keeps its own context, which rho can't report on"),
        // A steer goes into the turn as another prompt, which ACP v2 takes.
        Can::Steer if adapter.is_some_and(|adapter| adapter.protocol == AcpProtocol::V2) => {
            return None
        }
        Can::Steer => format!(
            "{agent} takes a message mid-turn only over ACP v2, which its adapter has not been seen to speak"
        ),
        // Its agent's session opened on them as its first turn started.
        Can::RuntimeOptions if turn_started => started(agent),
        Can::RuntimeOptions => return None,
        // `Unknown`, which this daemon never asks about.
        _ => format!("{agent} can't do that"),
    };
    Some(reason)
}

/// What a session `engine` runs tells its clients it can do: every
/// capability, each it cannot with why.
pub(super) fn engine_event(engine: SessionEngine) -> wire::SessionEvent {
    wire::SessionEvent::Engine {
        engine: engine.runtime.into(),
        capabilities: ALL
            .into_iter()
            .map(|capability| {
                wire::SessionCapabilityStatus::new(capability, unavailable(engine, capability))
            })
            .collect(),
    }
}

/// `Ok` when a session `engine` runs can do `capability`, else the typed
/// refusal, which names the capability and says why.
pub(super) fn require(
    engine: SessionEngine,
    capability: SessionCapability,
) -> Result<(), RpcError> {
    match unavailable(engine, capability) {
        None => Ok(()),
        Some(reason) => Err(refusal(engine.runtime, capability, reason)),
    }
}

/// The refusal of `capability` for a session `engine` runs, which only
/// Rho's own loop serves: the table's reason, which it must have.
pub(super) fn rho_only(engine: AgentRuntime, capability: SessionCapability) -> RpcError {
    let reason = unavailable(engine.into(), capability);
    debug_assert!(
        reason.is_some(),
        "{capability:?} is advertised for a {} session, yet only rho's loop serves it",
        engine.as_str()
    );
    let reason = reason.unwrap_or_else(|| format!("{} can't do that", engine.display_name()));
    refusal(engine, capability, reason)
}

/// Why a session `agent` runs cannot change its runtime options once a turn
/// started.
fn started(agent: &str) -> String {
    format!(
        "the session has already started, and {agent} opened it with its options at its first turn"
    )
}

fn refusal(engine: AgentRuntime, capability: SessionCapability, reason: String) -> RpcError {
    let data = serde_json::to_value(wire::EngineUnsupported::new(capability, engine.into()))
        .expect("an engine refusal serializes");
    RpcError::new(ErrorCode::EngineUnsupported, reason).with_data(data)
}
