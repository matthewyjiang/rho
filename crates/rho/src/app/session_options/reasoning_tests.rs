use pretty_assertions::assert_eq;
use rho_protocol as wire;
use rho_providers::reasoning::ReasoningLevel;

use super::reasoning_options;
use crate::app::session_runtime::CurrentModel;

fn model(provider: &str, model: &str) -> CurrentModel {
    CurrentModel {
        provider: provider.into(),
        model: model.into(),
        auth: crate::config::provider_default_auth(provider),
    }
}

// Covers: a model the catalog does not know offers every level at the
// session's current one, and a model whose reasoning is fixed offers none,
// so hosts render no picker that can never change.
// Owner: session options
#[test]
fn reasoning_options_follow_the_model_capabilities() {
    assert_eq!(
        reasoning_options(Some(&model("test", "model")), ReasoningLevel::High),
        Some(wire::ReasoningOptions {
            current: wire::ReasoningLevel::High,
            available: vec![
                wire::ReasoningLevel::Off,
                wire::ReasoningLevel::Minimal,
                wire::ReasoningLevel::Low,
                wire::ReasoningLevel::Medium,
                wire::ReasoningLevel::High,
                wire::ReasoningLevel::Xhigh,
                wire::ReasoningLevel::Max,
            ],
        })
    );
    assert_eq!(
        reasoning_options(
            Some(&model("github-copilot", "gpt-4.1")),
            ReasoningLevel::High
        ),
        None
    );
}
