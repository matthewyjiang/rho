//! The Claude model vocabulary Rho offers when a surface picks one.
//!
//! Rho does not resolve Claude model names. The model is a pass-through, and
//! the adapter advertises only a few current choices, so this list is
//! deliberately limited to family aliases: Claude resolves each one to the
//! latest model in that family, which keeps the list stable across model
//! launches. A full model id remains valid everywhere Rho accepts a model, it
//! is simply not offered as a row.

use rho_providers::reasoning::ReasoningLevel;

/// `runtime` value that selects the Claude Code CLI for an internal agent.
/// Matches the agent frontmatter vocabulary (`runtime: claude-cli`).
pub const CLAUDE_CLI_RUNTIME_KEY: &str = "claude-cli";

/// Claude effort for a Rho `reasoning:` level. Claude accepts `low`,
/// `medium`, `high`, `xhigh`, and `max`; `off` and `minimal` have none.
pub fn claude_effort(level: ReasoningLevel) -> Option<&'static str> {
    match level {
        ReasoningLevel::Off | ReasoningLevel::Minimal => None,
        ReasoningLevel::Low => Some("low"),
        ReasoningLevel::Medium => Some("medium"),
        ReasoningLevel::High => Some("high"),
        ReasoningLevel::Xhigh => Some("xhigh"),
        ReasoningLevel::Max => Some("max"),
    }
}

/// The adapter's model select option id, which a run's model sets through
/// `_meta` and `ANTHROPIC_MODEL` instead ([`super::policy`]).
pub(crate) const MODEL_CONFIG_ID: &str = "model";

/// The adapter's highest-priority session model source.
pub const MODEL_ENV: &str = "ANTHROPIC_MODEL";

/// The model a session reports that runs on its account's default. A session
/// pinned to it runs on that too, whatever model the settings files it loads
/// name (claude-agent-acp 0.114.0, against a recording API).
pub const DEFAULT_MODEL: &str = "default";

/// The adapter's effort select option id, a runtime option a person may set
/// in place of the agent's own level.
pub const EFFORT_CONFIG_ID: &str = "effort";

/// Where the select options the adapter last offered a new session are
/// kept, for the options a session opens with ([`crate::runtime_options`]).
/// Its models are the list above, not these.
pub(crate) const OPTIONS_CACHE: crate::acp_runtime::seen_options::SeenOptionsCache =
    crate::acp_runtime::seen_options::SeenOptionsCache {
        file: "claude-cli-options.json",
        runtime: CLAUDE_CLI_RUNTIME_KEY,
    };

/// One offered Claude model alias.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaudeModelAlias {
    /// Value passed through as the Claude session `model` option.
    pub name: &'static str,
    /// Row detail text, phrased for a picker.
    pub detail: &'static str,
}

/// Aliases offered in every Claude model picker, strongest family first.
pub const CLAUDE_MODEL_ALIASES: &[ClaudeModelAlias] = &[
    ClaudeModelAlias {
        name: "fable",
        detail: "Latest Claude Fable. Subscription plans differ in which families they include.",
    },
    ClaudeModelAlias {
        name: "opus",
        detail: "Latest Claude Opus. Subscription plans differ in which families they include.",
    },
    ClaudeModelAlias {
        name: "sonnet",
        detail: "Latest Claude Sonnet. Subscription plans differ in which families they include.",
    },
    ClaudeModelAlias {
        name: "haiku",
        detail: "Latest Claude Haiku. Subscription plans differ in which families they include.",
    },
];

/// Claude Code's models as rho offers them, each with its detail: the
/// CLI's own default (`None`), then each alias.
pub fn offered_models() -> impl Iterator<Item = (Option<&'static str>, &'static str)> {
    std::iter::once((None, CLAUDE_DEFAULT_MODEL_DETAIL)).chain(
        CLAUDE_MODEL_ALIASES
            .iter()
            .map(|alias| (Some(alias.name), alias.detail)),
    )
}

/// Whether `model` is one of the offered aliases.
///
/// Used to decide whether a configured model already has a row, not to
/// validate it: Claude accepts full model ids that this list never carries.
pub fn is_offered_alias(model: &str) -> bool {
    CLAUDE_MODEL_ALIASES.iter().any(|alias| alias.name == model)
}

/// How Claude Code names itself where Rho would otherwise name a provider.
///
/// Display only: it fills the source slot in a `<source>/<model>` reference on
/// picker rows, status lines, and badges, and matches the `/login claude-code`
/// target a user types. It is not the persisted `runtime` key, which is
/// [`CLAUDE_CLI_RUNTIME_KEY`] (`claude-cli`).
pub const CLAUDE_CODE_SOURCE_LABEL: &str = "claude-code";

/// Label for the row that sets no model and lets Claude Code choose.
pub const CLAUDE_DEFAULT_MODEL_LABEL: &str = "Claude Code default";

/// Detail for the default row.
pub const CLAUDE_DEFAULT_MODEL_DETAIL: &str =
    "Set no model and use whichever model Claude Code selects.";

/// How a pinned model reads on a status line or badge when Claude Code picks
/// the model itself.
pub const CLAUDE_DEFAULT_MODEL_BADGE: &str = "default";
