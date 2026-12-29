use serde::{Deserialize, Serialize};

/// How an agent's own instructions combine with Rho's prompt. Saved on a
/// session's header as `{"extend": text}` or `{"replace": text}`, so the
/// session keeps its instructions after the definition changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptPolicy {
    Extend(String),
    Replace(String),
}

impl PromptPolicy {
    /// The same text without Rho's prompt, which brings the person's own
    /// `AGENTS.md`: for a session that answers in a Discord channel.
    pub(crate) fn alone(self) -> Self {
        match self {
            Self::Extend(text) | Self::Replace(text) => Self::Replace(text),
        }
    }
}
