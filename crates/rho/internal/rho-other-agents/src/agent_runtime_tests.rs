use super::AgentRuntime;

// Covers: no custom provider may take the provider a runtime names its
// models under, since a model's provider says which runtime runs it
// (`model_runtime`). The reserved list lives in rho-providers, apart from
// the runtimes, so a new runtime must be added there too.
// Owner: agent runtime model providers
#[test]
fn every_runtime_model_provider_is_reserved_from_custom_providers() {
    for runtime in AgentRuntime::ALL {
        let Some(provider) = runtime.model_provider() else {
            continue;
        };
        assert!(
            rho_providers::provider::validate_custom_provider_name(provider).is_err(),
            "{runtime}: custom providers may take `{provider}`"
        );
    }
}

// Covers: a model named under an agent runtime's provider runs on that
// runtime, whose agent keeps its own conversation, so the TUI never asks
// before switching it; any other provider runs on rho's loop.
// Owner: agent runtime model providers
#[test]
fn model_provider_names_its_runtime() {
    for (provider, runtime) in [
        ("openai", AgentRuntime::Rho),
        ("claude-code", AgentRuntime::ClaudeCli),
        ("antigravity", AgentRuntime::Antigravity),
        ("devin", AgentRuntime::Devin),
        ("kiro", AgentRuntime::Kiro),
    ] {
        pretty_assertions::assert_eq!(
            AgentRuntime::of_model_provider(provider),
            runtime,
            "{provider}"
        );
    }
}
