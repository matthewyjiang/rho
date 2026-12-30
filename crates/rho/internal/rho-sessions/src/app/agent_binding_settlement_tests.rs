use crate::config::Config;

#[test]
fn only_capability_backed_providers_prepare_capabilities_during_startup() {
    let refresh = super::ProviderRefreshStatus::NotAttempted;
    let xai = Config::with_model("xai", "unseen-model", "xai-api-key");
    let kimi = Config::with_model("kimi-code", "unseen-model", "kimi-oauth");
    let anthropic = Config::with_model("anthropic", "unseen-model", "anthropic-api-key");

    assert!(!super::needs_startup_capability_refresh(
        &xai,
        xai.expect_conversation_model(),
        &refresh
    ));
    assert!(super::needs_startup_capability_refresh(
        &kimi,
        kimi.expect_conversation_model(),
        &refresh
    ));
    assert!(super::needs_startup_capability_refresh(
        &anthropic,
        anthropic.expect_conversation_model(),
        &refresh
    ));
}
