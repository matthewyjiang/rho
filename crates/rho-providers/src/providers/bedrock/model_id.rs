//! Bedrock model ids for Anthropic models, and the Anthropic ids they name.
//!
//! A Bedrock id is `anthropic.{model}-v{n}:{m}`, optionally behind a
//! geography prefix (`us.`, `eu.`, `global.`) for a cross-region inference
//! profile, and optionally inside an ARN. Model policy (thinking, effort,
//! catalog metadata) is keyed by the Anthropic id.

/// The provider whose model list says how Claude models think.
pub(crate) const CLAUDE_LIST: &str = "anthropic";

/// The Anthropic model id `bedrock_id` serves, such as
/// `claude-sonnet-4-5-20250929` for `us.anthropic.claude-sonnet-4-5-20250929-v1:0`.
/// `None` for an id that does not name an Anthropic model, such as an
/// application inference profile ARN.
pub(crate) fn anthropic_model_id(bedrock_id: &str) -> Option<&str> {
    let id = bedrock_id.rsplit('/').next().unwrap_or(bedrock_id);
    let model = match id.split_once("anthropic.") {
        Some((prefix, model)) if prefix.is_empty() || is_geography_prefix(prefix) => model,
        _ => return None,
    };
    let model = strip_version(model);
    (!model.is_empty()).then_some(model)
}

/// `us.`, `eu.`, `global.`: one lowercase label and a dot.
fn is_geography_prefix(prefix: &str) -> bool {
    prefix
        .strip_suffix('.')
        .is_some_and(|label| !label.is_empty() && label.bytes().all(|b| b.is_ascii_lowercase()))
}

/// Drops a trailing `-v{n}` with an optional `:{m}`.
fn strip_version(model: &str) -> &str {
    let without_minor = match model.rsplit_once(':') {
        Some((head, minor)) if is_digits(minor) => head,
        _ => model,
    };
    match without_minor.rsplit_once("-v") {
        Some((head, major)) if is_digits(major) => head,
        _ => without_minor,
    }
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
#[path = "model_id_tests.rs"]
mod tests;
