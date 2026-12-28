use pretty_assertions::assert_eq;
use rho_sdk::ReasoningLevel;

use super::CompactionConfig;
use crate::{
    agent::ResolvedRhoModel,
    config::{AuthOrigin, Config},
};

// Covers: turning auto compaction off in the settings leaves a session
// compacting on its own.
// Owner: config to compaction wiring
#[test]
fn auto_compact_setting_decides_whether_a_threshold_applies() {
    for auto_compact in [true, false] {
        let config = Config {
            auto_compact,
            ..Config::default()
        };
        let threshold =
            CompactionConfig::from(&config).threshold_tokens(/*context_window*/ 200_000);
        assert_eq!(threshold.is_some(), auto_compact);
    }
}

// Covers: `[internal_agents.compaction]` fails to route text-summary
// compaction to the configured model, loses an alias, ignores reasoning, or
// drops the config's providers, which a custom host needs to be found; an
// unset entry must keep the session model.
// Owner: config to compaction wiring
#[test]
fn compaction_internal_agent_selects_the_summarizer_model() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();

    for (case, entry, expected) in [
        ("unset", "", None),
        (
            "alias with default reasoning",
            "[internal_agents.compaction]\nmodel = \"@cheap\"\n",
            Some(ResolvedRhoModel {
                providers: Default::default(),
                provider: "anthropic".into(),
                model: "claude-haiku-4-5".into(),
                auth: "anthropic-api-key".into(),
                auth_origin: AuthOrigin::Inferred,
                reasoning: ReasoningLevel::Low,
            }),
        ),
        (
            "explicit reasoning",
            "[internal_agents.compaction]\nprovider = \"openai\"\nmodel = \"gpt-5.5-mini\"\nauth = \"api-key\"\nreasoning = \"medium\"\n",
            Some(ResolvedRhoModel {
                providers: Default::default(),
                provider: "openai".into(),
                model: "gpt-5.5-mini".into(),
                auth: "api-key".into(),
                auth_origin: AuthOrigin::Configured,
                reasoning: ReasoningLevel::Medium,
            }),
        ),
        (
            "custom host",
            "[providers.custom.summhost]\nbase_url = \"http://127.0.0.1:9/v1\"\n\n[internal_agents.compaction]\nprovider = \"summhost\"\nmodel = \"local-model\"\nauth = \"none\"\n",
            Some(ResolvedRhoModel {
                providers: Default::default(),
                provider: "summhost".into(),
                model: "local-model".into(),
                auth: "none".into(),
                auth_origin: AuthOrigin::Configured,
                reasoning: ReasoningLevel::Low,
            }),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            format!(
                "[model]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\n\n[model.aliases]\ncheap = \"anthropic/claude-haiku-4-5\"\n\n{entry}"
            ),
        )
        .unwrap();

        let config = Config::load(Some(path)).unwrap();
        // Every summarizer is built on the providers of its config.
        let expected = expected.map(|model| ResolvedRhoModel {
            providers: config.providers.clone(),
            ..model
        });

        assert_eq!(CompactionConfig::from(&config).summarizer, expected, "{case}");
    }
}

// Covers: a summary of a Discord channel written by a model that searches X
// Owner: config to compaction wiring
#[test]
fn only_a_summarizer_of_xai_is_dropped() {
    let summarizer = |provider: &str| {
        let mut config = Config::default();
        config.set_internal_agent_model(
            "compaction",
            provider.into(),
            "model".into(),
            "auth".into(),
        );
        config.drop_xai_summarizer();
        CompactionConfig::from(&config)
            .summarizer
            .map(|model| model.provider)
    };
    assert_eq!(
        ["xai", "xai-oauth", "openai"].map(summarizer),
        [None, None, Some("openai".into())]
    );
}
