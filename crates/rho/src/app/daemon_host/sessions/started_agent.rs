//! What decides the runtime of a session another session starts, and what
//! the session takes from its starter, read before it opens.
//!
//! A runtime or a model the `new` names decides it. A session that names no
//! agent runs on the runtime a person chose for the sessions its starter
//! starts (Child Sessions), as that runtime's own agent. One that names an
//! agent runs by what the agent is:
//!
//! - An agent on its starter's model (`session_model: starter`) runs on its
//!   starter's runtime, model and effort, whatever that choice says, where
//!   the starter runs on rho's loop or Claude Code.
//! - An agent that reports to its starter (`starter_hears: reports`) runs on
//!   the chosen runtime.
//! - Any other runs on rho's loop.
//!
//! An agent the runtime so decided can't run (`agent::on_runtime`) is
//! refused, naming who decided it and why, rather than run elsewhere, on a
//! runtime or model nobody chose.
//!
//! The agent is read from the catalog of the workspace the `new` names,
//! under its client's project trust, before any worktree is added for it,
//! so a refusal adds none. The session binds the worktree's catalog when
//! one is added, whose project agents may differ from the workspace's.

use std::{collections::BTreeMap, path::Path};

use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::{ReasoningLevel, SessionId};

use super::{LoadedSession, Sessions};
use crate::{
    agent::{
        on_runtime, AgentCatalog, AgentDefinition, AgentRuntime, SessionAge, SessionModel,
        StarterHears, DEFAULT_AGENT_ID,
    },
    config::{AuthOrigin, Config, InternalAgentModelConfig},
    workspace::ProjectTrusts,
};

/// A `new` of a session another session starts, as
/// [`Sessions::started_agent`] reads it.
pub(super) struct StartRequest<'a> {
    pub(super) workspace: &'a Path,
    /// The agent it names.
    pub(super) agent: Option<&'a str>,
    pub(super) trust: ProjectTrusts,
    /// The session whose choice applies to it, and the runtime of that
    /// choice, `None` for rho's loop.
    pub(super) choosing: &'a SessionId,
    pub(super) chosen: Option<wire::AgentRuntime>,
    pub(super) names: Names,
}

/// What a `new` names that decides its session's runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Names {
    /// A model, which replaces any other, so rho's loop unless it names a
    /// runtime, or a runtime's own agent, too.
    Model,
    /// This runtime, so its agent runs there.
    Runtime(wire::AgentRuntime),
    /// Neither: its agent and its starter's choice decide.
    Neither,
}

/// What decides a new session's runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RuntimeFrom {
    /// Its `new`: the runtime, agent, or model it names, or, with no choice
    /// that applies, rho's loop.
    Request,
    /// The choice of its choosing session: another runtime, or `None` for
    /// rho's loop.
    Choice(Option<wire::AgentRuntime>),
    /// Its starter, which runs on this one.
    Starter(AgentRuntime),
}

impl RuntimeFrom {
    /// The runtime of the session of a `new` that names `names` and
    /// `agent`, under the choice `chosen`. `starters` is the model its
    /// starter runs on, for an agent that opens on it.
    fn of(
        names: Names,
        agent: NamedAgent<'_>,
        chosen: Option<wire::AgentRuntime>,
        starters: Option<&StartersModel>,
    ) -> Self {
        match (names, agent) {
            (Names::Model | Names::Runtime(_), _) => Self::Request,
            (Names::Neither, NamedAgent::None) => Self::Choice(chosen),
            // Its bind fails, naming why.
            (Names::Neither, NamedAgent::Unknown) => Self::Request,
            (Names::Neither, NamedAgent::Is(agent)) => match (starters, agent.starter_hears) {
                (Some(starters), _) => Self::Starter(starters.runtime()),
                (None, StarterHears::Reports) => Self::Choice(chosen),
                (None, StarterHears::TurnEnds) => Self::Request,
            },
        }
    }

    /// The runtime it names, if it names another than rho's loop.
    pub(super) fn runtime(self) -> Option<wire::AgentRuntime> {
        match self {
            Self::Request | Self::Starter(AgentRuntime::Rho) => None,
            Self::Choice(runtime) => runtime,
            Self::Starter(runtime) => Some(runtime.into()),
        }
    }

    /// Who decided the runtime, as a refusal of a session on it says it of
    /// the session `choosing`; `None` when the `new` did.
    pub(super) fn decided_by(self, choosing: &SessionId) -> Option<String> {
        match self {
            Self::Request => None,
            Self::Choice(_) => Some(format!("chosen for the sessions {choosing} starts")),
            Self::Starter(_) => Some(format!("which {choosing}, its starter, runs on")),
        }
    }

    /// A changed choice only invalidates a runtime picked by that choice.
    pub(super) fn check_choice(
        self,
        choosing: &SessionId,
        now: Option<wire::AgentRuntime>,
    ) -> Result<(), RpcError> {
        match self {
            Self::Choice(decided) if now != decided => Err(RpcError::new(
                ErrorCode::SessionOpenFailed,
                format!(
                    "could not open the session: the runtime chosen for the sessions {choosing} starts changed while it opened; start it again"
                ),
            )),
            Self::Request | Self::Choice(_) | Self::Starter(_) => Ok(()),
        }
    }
}

/// The agent a `new` names.
#[derive(Clone, Copy)]
enum NamedAgent<'a> {
    None,
    /// One the catalog does not have, or a catalog that does not read.
    Unknown,
    Is(&'a AgentDefinition),
}

/// A session another session starts: what decides its runtime, and what it
/// takes from its starter.
#[derive(Clone, Debug)]
pub(super) struct StartedAgent {
    pub(super) runtime_from: RuntimeFrom,
    /// The agent it names, when the catalog has it.
    named: Option<AgentDefinition>,
    /// The model its starter runs on, for an agent with `session_model:
    /// starter` whose `new` named no model.
    starters: Option<StartersModel>,
}

impl StartedAgent {
    /// Refuses the agent it names when `runtime`, which the choice of
    /// `choosing` or that session itself decided, can't run it, under the
    /// config's `[internal_agents]` `entries`. A runtime its `new` named
    /// refuses it as it binds.
    pub(super) fn check_runs_on(
        &self,
        runtime: AgentRuntime,
        choosing: &SessionId,
        entries: &BTreeMap<String, InternalAgentModelConfig>,
    ) -> Result<(), RpcError> {
        let (Some(named), Some(decided_by)) = (&self.named, self.runtime_from.decided_by(choosing))
        else {
            return Ok(());
        };
        let Err(refused) = on_runtime(named, runtime, entries, SessionAge::New) else {
            return Ok(());
        };
        Err(RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!(
                "could not open the session as agent '{}' on {}, {decided_by}: {}; tell the person, since only they can choose what those sessions run on",
                named.id,
                runtime.display_name(),
                refused.why,
            ),
        ))
    }

    /// The model it opens on, its starter's, on `runtime`, the session's.
    /// `None` for a starter on another runtime, whose models `runtime` does
    /// not run: the session then opens on the chosen model, as any other.
    pub(super) fn starters_on(&self, runtime: AgentRuntime) -> Option<&StartersModel> {
        self.starters
            .as_ref()
            .filter(|starters| starters.runtime() == runtime)
    }
}

/// What a session an agent with `session_model: starter` starts opens on:
/// what its starter runs on, taken as that session resolved it, as a saved
/// session restores its own, since it runs it already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StartersModel {
    Rho(RhoModel),
    ClaudeCode(ClaudeModel),
}

/// The model, auth and reasoning a session of rho's loop runs on, as its
/// options show them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RhoModel {
    model: wire::ModelRef,
    auth: String,
    reasoning: Option<ReasoningLevel>,
}

/// The model and effort a Claude Code session runs on, each Claude's own
/// default when `None`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClaudeModel {
    pub(super) model: Option<String>,
    pub(super) effort: Option<ReasoningLevel>,
}

impl RhoModel {
    /// Puts this model and reasoning on `config`, as the conversation's.
    pub(super) fn apply_to(&self, config: &mut Config) {
        config.set_conversation_model(
            self.model.provider.clone(),
            self.model.model.clone(),
            self.auth.clone(),
            AuthOrigin::Configured,
        );
        if let Some(reasoning) = self.reasoning {
            config.reasoning = reasoning;
        }
    }
}

impl StartersModel {
    fn runtime(&self) -> AgentRuntime {
        match self {
            Self::Rho(_) => AgentRuntime::Rho,
            Self::ClaudeCode(_) => AgentRuntime::ClaudeCli,
        }
    }

    /// What `starter` runs on, as its clients are told it, since its turn
    /// holds its engine; `None` on a runtime that runs none of rho's agents.
    fn of(starter: &LoadedSession) -> Option<Self> {
        let options = starter.feed.options();
        match starter.runtime {
            AgentRuntime::Rho => Some(Self::Rho(RhoModel {
                model: options.model.current,
                auth: options.model.auth,
                reasoning: options.reasoning.and_then(|reasoning| {
                    crate::app::session_options::reasoning_from_wire(reasoning.current)
                }),
            })),
            AgentRuntime::ClaudeCli => starter.claude_model().map(Self::ClaudeCode),
            AgentRuntime::Antigravity | AgentRuntime::Devin | AgentRuntime::Kiro => None,
        }
    }
}

impl LoadedSession {
    /// What the session's Claude Code agent runs on now.
    fn claude_model(&self) -> Option<ClaudeModel> {
        self.claude_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Its agent's later turns run on `model`, as the change that sets it
    /// says while it holds the engine.
    pub(super) fn set_claude_model(&self, model: Option<ClaudeModel>) {
        *self
            .claude_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = model;
    }
}

impl Sessions {
    /// What decides the runtime of the session `request` starts, and what
    /// it takes from its starter.
    pub(super) async fn started_agent(&self, request: StartRequest<'_>) -> StartedAgent {
        let StartRequest {
            workspace,
            agent,
            trust,
            choosing,
            chosen,
            names,
        } = request;
        // With no agent named, another runtime than rho's loop runs its own
        // agent, which is on no starter's model: nothing to look up.
        let runs = agent.or_else(|| {
            let on = match names {
                Names::Model => None,
                Names::Runtime(runtime) => Some(runtime),
                Names::Neither => chosen,
            };
            on.is_none_or(|runtime| runtime == wire::AgentRuntime::Rho)
                .then_some(DEFAULT_AGENT_ID)
        });
        let definition = match runs {
            Some(id) => {
                let (cwd, id) = (workspace.to_path_buf(), id.to_owned());
                tokio::task::spawn_blocking(move || {
                    let catalog = AgentCatalog::discover(&cwd, trust).ok()?;
                    Some(catalog.find(&id).ok()?.definition.clone())
                })
                .await
                .ok()
                .flatten()
            }
            None => None,
        };
        let on_starters = names != Names::Model
            && definition
                .as_ref()
                .is_some_and(|definition| definition.session_model == SessionModel::Starter);
        // A starter that is not loaded, as one whose finished run's subagent
        // starts the session, names no model, nor does one on a runtime that
        // runs none of rho's agents: the agent then opens as any other.
        let starters = on_starters
            .then(|| {
                let starter = self.loaded().get(choosing).cloned();
                let model = starter.as_deref().and_then(StartersModel::of);
                if model.is_none() {
                    tracing::info!(%choosing, "the starter is not loaded, or on a runtime that runs none of rho's agents; the session opens on the chosen model");
                }
                model
            })
            .flatten();
        let runtime_from = RuntimeFrom::of(
            names,
            match (agent, &definition) {
                (None, _) => NamedAgent::None,
                (Some(_), None) => NamedAgent::Unknown,
                (Some(_), Some(definition)) => NamedAgent::Is(definition),
            },
            chosen,
            starters.as_ref(),
        );
        StartedAgent {
            runtime_from,
            named: definition.filter(|_| agent.is_some()),
            starters,
        }
    }
}
