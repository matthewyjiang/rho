//! The names that `[internal_agents]` and definition files can claim.
//! Loading settings must not construct the agents or load their prompts.

use rho_other_agents::agent_runtime::AgentRuntime;
use thiserror::Error;

#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("invalid agent ID '{value}': {reason}")]
pub struct AgentIdError {
    value: String,
    reason: &'static str,
}

pub(crate) fn validate_agent_id(value: &str) -> Result<(), AgentIdError> {
    let invalid = |reason| AgentIdError {
        value: value.to_string(),
        reason,
    };
    if value.is_empty() || value.len() > 64 {
        return Err(invalid("must contain 1-64 characters"));
    }
    if value.starts_with('-') || value.ends_with('-') || value.contains("--") {
        return Err(invalid("must use single hyphens only between segments"));
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(invalid(
            "must contain only lowercase ASCII letters, digits, and hyphens",
        ));
    }
    Ok(())
}

macro_rules! agent_keys {
    ($name:ident { $($variant:ident => $id:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum $name { $($variant),+ }

        impl $name {
            pub(crate) const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub(crate) const fn id(self) -> &'static str {
                match self { $(Self::$variant => $id),+ }
            }

            pub(crate) fn named(id: &str) -> Option<Self> {
                match id { $($id => Some(Self::$variant),)+ _ => None }
            }
        }
    };
}

agent_keys! { Builtin {
    Default => "default",
    Bot => "bot",
    Explorer => "explorer",
    Lead => "lead",
    Orchestrator => "orchestrator",
    PrWorker => "pr-worker",
    Reviewer => "reviewer",
    Worker => "worker",
    ClaudeCli => "claude-cli",
    Antigravity => "antigravity",
    Devin => "devin",
    Kiro => "kiro",
}}

agent_keys! { InternalAgent {
    SessionTitle => "session-title",
    Advisor => "advisor",
    PermissionClassifier => "permission-classifier",
    Compaction => "compaction",
    PromptSuggestion => "prompt-suggestion",
}}

pub(crate) const SESSION_TITLE_AGENT_ID: &str = InternalAgent::SessionTitle.id();
pub(crate) const ADVISOR_AGENT_ID: &str = InternalAgent::Advisor.id();
pub(crate) const PERMISSION_CLASSIFIER_AGENT_ID: &str = InternalAgent::PermissionClassifier.id();
pub(crate) const COMPACTION_AGENT_ID: &str = InternalAgent::Compaction.id();
pub(crate) const PROMPT_SUGGESTION_AGENT_ID: &str = InternalAgent::PromptSuggestion.id();

/// Config entry, `[internal_agents.permission-classifier-screen]`, naming a
/// decision model or another chat model that answers the screen in place of
/// the classifier's own model. It is not an agent: it has no prompt or tools.
pub(crate) const DECISION_SCREEN_ID: &str = "permission-classifier-screen";

pub(crate) fn is_internal_agent_id(id: &str) -> bool {
    InternalAgent::named(id).is_some()
}

/// Neither an advisor mirroring the executor nor a classifier falling back
/// to the executor can do its job.
pub(crate) fn internal_agent_requires_model(id: &str) -> bool {
    match InternalAgent::named(id) {
        Some(InternalAgent::Advisor | InternalAgent::PermissionClassifier) => true,
        Some(
            InternalAgent::SessionTitle
            | InternalAgent::Compaction
            | InternalAgent::PromptSuggestion,
        )
        | None => false,
    }
}

/// Only the advisor can delegate its free-form reply to Claude Code.
pub(crate) fn internal_agent_accepts_claude_runtime(id: &str) -> bool {
    match InternalAgent::named(id) {
        Some(InternalAgent::Advisor) => true,
        Some(
            InternalAgent::PermissionClassifier
            | InternalAgent::SessionTitle
            | InternalAgent::Compaction
            | InternalAgent::PromptSuggestion,
        )
        | None => false,
    }
}

/// An id Rho owns, so catalog files and model overrides cannot take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReservedId {
    /// Internal agents, reserved from every tier.
    Internal,
    /// Built-in agents, reserved from plugins only.
    BuiltIn,
    /// Ids Rho uses outside the catalog (the permission screen's
    /// `[internal_agents]` key), reserved from plugins only.
    Host,
    /// The runtimes' session agents ([`AgentRuntime::session_agent`]), built
    /// in and reserved from every tier.
    Runtime(AgentRuntime),
}

impl ReservedId {
    pub(crate) fn of(id: &str) -> Option<Self> {
        if is_internal_agent_id(id) {
            Some(Self::Internal)
        } else if let Some(runtime) = AgentRuntime::ALL
            .into_iter()
            .find(|runtime| runtime.session_agent() == Some(id))
        {
            Some(Self::Runtime(runtime))
        } else if Builtin::named(id).is_some() {
            Some(Self::BuiltIn)
        } else if id == DECISION_SCREEN_ID {
            Some(Self::Host)
        } else {
            None
        }
    }
}
