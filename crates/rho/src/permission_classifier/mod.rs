mod budget;
mod classify;
mod transcript;
mod verdict;

use budget::{TranscriptBudget, TranscriptOverBudget};
pub(crate) use classify::{
    check_screen_config, classify_capability_request, screen_allow_percent, screen_warning,
    ClassifyRequest, DECISION_SCREEN_ID,
};
#[cfg(test)]
pub(crate) use transcript::render_classifier_transcript;
pub(crate) use verdict::{
    review_verdict, screen_verdict, ClassifierVerdict, ScreenVerdict, CLASSIFIER_POLICY,
    DEFAULT_SCREEN_ALLOW_PERCENT, REVIEW_QUESTION, SCREEN_ALLOW_PERCENT_RANGE, SCREEN_QUESTION,
};

/// Whether `config` names a model for the classifier, without which a
/// session can't be put in Auto. The model may still fail to run, as with
/// no sign-in.
pub(crate) fn model_configured(config: &crate::config::Config) -> bool {
    config
        .internal_agent_model(crate::agent::PERMISSION_CLASSIFIER_AGENT_ID)
        .is_some()
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod transcript_tests;

#[cfg(test)]
#[path = "verdict_tests.rs"]
mod verdict_tests;

#[cfg(test)]
#[path = "classify_tests.rs"]
mod classify_tests;
