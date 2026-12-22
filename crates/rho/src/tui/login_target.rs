//! `/login` and `/logout` argument routing for external runtimes and hosts.

use rho_providers::provider::OpenAiCompatibleApi;

use crate::agent::AgentRuntime;

use super::claude_login::CLAUDE_CODE_TARGET;

/// Agent runtime sign-ins, which are not Rho provider credentials: each
/// runtime runs its own agent, for subagents and for daemon sessions.
///
/// A runtime whose vendor is also a model provider nests under that
/// vendor's login group, since it is not a model provider for Rho's own
/// agent loop; one whose vendor is not stands as its own row.
pub(super) fn external_login_methods() -> [ExternalLoginMethod; 4] {
    [
        ExternalLoginMethod {
            placement: LoginPlacement::InGroup("anthropic"),
            runtime: AgentRuntime::ClaudeCli,
            value: CLAUDE_CODE_TARGET,
            name: "Claude Code",
            detail: "Uses Claude Code through claude-agent-acp, not Anthropic API billing. \
Claude Code manages credentials, not Rho.",
        },
        ExternalLoginMethod {
            placement: LoginPlacement::InGroup("google"),
            runtime: AgentRuntime::Antigravity,
            value: AgentRuntime::Antigravity.as_str(),
            name: "Antigravity",
            detail: "Uses the agy CLI, not Gemini API billing. \
agy manages credentials, not Rho.",
        },
        ExternalLoginMethod {
            placement: LoginPlacement::OwnRow,
            runtime: AgentRuntime::Devin,
            value: AgentRuntime::Devin.as_str(),
            name: "Devin",
            detail: "Uses the devin CLI and your Devin plan's quota. \
The Devin CLI manages credentials, not Rho.",
        },
        ExternalLoginMethod {
            placement: LoginPlacement::OwnRow,
            runtime: AgentRuntime::Kiro,
            value: AgentRuntime::Kiro.as_str(),
            name: "Kiro",
            detail: "Uses kiro-cli and your Kiro plan's credits. \
kiro-cli manages credentials, not Rho.",
        },
    ]
}

/// Where the login picker offers an agent runtime's sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoginPlacement {
    /// Among the methods of the login group with this id.
    InGroup(&'static str),
    /// As a row of its own beside the login groups.
    OwnRow,
}

/// One login method backed by an agent runtime rather than a Rho credential.
pub(super) struct ExternalLoginMethod {
    /// Where the login picker offers it.
    pub(super) placement: LoginPlacement,
    /// The runtime this sign-in is for.
    pub(super) runtime: AgentRuntime,
    /// Picker value, which is also the `/login` argument.
    pub(super) value: &'static str,
    /// Runtime name; the picker label adds the shared runtime marker.
    pub(super) name: &'static str,
    pub(super) detail: &'static str,
}

impl ExternalLoginMethod {
    /// Picker label, marked the same way for every agent runtime, and as a
    /// preview while its runtime is one.
    pub(super) fn label(&self) -> String {
        let preview = if self.runtime.is_preview() {
            ", preview"
        } else {
            ""
        };
        format!("{} (agent runtime{preview})", self.name)
    }
}

/// What a `/login` or `/logout` argument names.
///
/// Parsed once at each command or picker boundary so the provider flows never
/// re-sniff for an external runtime.
pub(super) enum SignInTarget {
    /// Claude Code, which owns its credential.
    ClaudeCode,
    /// Antigravity's `agy` CLI, which owns its Google sign-in.
    Antigravity,
    /// The Devin CLI, which owns its Devin sign-in.
    Devin,
    /// `kiro-cli`, which owns its Kiro sign-in.
    Kiro,
    /// Onboarding for a host that does not exist yet.
    NewCustomHost { api: OpenAiCompatibleApi },
    /// A Rho provider credential.
    Provider(String),
}

impl SignInTarget {
    pub(super) fn parse(value: &str) -> Self {
        let value = value.trim();
        if value.eq_ignore_ascii_case(CLAUDE_CODE_TARGET) {
            Self::ClaudeCode
        } else if value.eq_ignore_ascii_case(AgentRuntime::Antigravity.as_str()) {
            Self::Antigravity
        } else if value.eq_ignore_ascii_case(AgentRuntime::Devin.as_str()) {
            Self::Devin
        } else if value.eq_ignore_ascii_case(AgentRuntime::Kiro.as_str()) {
            Self::Kiro
        } else if let Some(api) = super::custom_provider_login::parse_custom_host_api(value) {
            Self::NewCustomHost { api }
        } else {
            Self::Provider(value.to_string())
        }
    }
}

#[cfg(test)]
#[path = "login_target_tests.rs"]
mod tests;
