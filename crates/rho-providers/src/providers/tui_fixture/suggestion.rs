//! Answers a request for the person's likely next message, which the
//! `prompt-suggestion` agent asks for after a turn. The message
//! `fixture suggestion <text>` has it suggest `<text>`; after any other
//! there is none.

use rho_sdk::{
    model::{ModelRequest, ModelResponse},
    ProviderError,
};

use super::{completed, last_user_text};

const PROMPT: &str = "fixture suggestion ";

// Decodes the material rho sends (`lay_out` in its
// `daemon_host/sessions/suggestion/request.rs`) rather than matching its
// instruction. Each message there is a JSON string, so it holds no blank line.
pub(super) fn intercept(
    request: &ModelRequest<'_>,
) -> Option<Result<ModelResponse, ProviderError>> {
    let material = last_user_text(request)?;
    let (person, _reply) = material
        .strip_prefix("The person's last messages, oldest first:\n\n")?
        .split_once("\n\nThe agent's last reply:\n\n")?;
    let (_, last) = person.rsplit_once("\n\n").unwrap_or(("", person));
    let last: String = serde_json::from_str(last).ok()?;
    Some(completed(last.strip_prefix(PROMPT).unwrap_or("NONE")))
}
