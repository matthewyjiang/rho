use pretty_assertions::assert_eq;
use rho_providers::{
    model::{ModelError, ProviderReportedErrorKind},
    providers::sdk_contract::provider_error_from_model_error,
};
use rho_sdk::{
    model::{ModelEvent, ModelIdentity, ModelResponse, ModelStopReason},
    provider::{ScriptedProvider, ScriptedTurn},
    Rho, SessionOptions,
};

use super::is_content_filtered;

// Covers: the providers and the SDK word a content filter's stop as rho does:
// compaction recognizes a provider's by its words, and would ask again after a
// reworded one
// Owner: model request accounting
#[tokio::test]
async fn every_crate_words_a_content_filters_stop_the_same() {
    let provider = provider_error_from_model_error(ModelError::ProviderReported {
        kind: ProviderReportedErrorKind::InvalidResponse,
        error_type: "response_incomplete".into(),
        message: "incomplete response returned, reason: content_filter".into(),
    });
    let session = Rho::builder()
        .provider(ScriptedProvider::new(
            ModelIdentity::new("test", "test", "filtered"),
            [ScriptedTurn::streaming(
                vec![ModelEvent::Stopped(ModelStopReason::Refusal)],
                ModelResponse::Assistant(Vec::new()),
            )],
        ))
        .build()
        .unwrap()
        .session(SessionOptions::default())
        .await
        .unwrap();
    let Err(rho_sdk::Error::Provider(sdk)) = session.complete("go").await else {
        panic!("a filtered answer without text fails");
    };

    for (name, error) in [("rho-providers", provider), ("rho-sdk", sdk)] {
        assert_eq!(
            (is_content_filtered(&error), error.is_retryable()),
            (true, false),
            "{name}: {error:?}"
        );
    }
}
