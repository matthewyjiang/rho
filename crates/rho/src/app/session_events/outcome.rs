//! How a turn ended, as the daemon protocol tells clients (#1669): the
//! model's answer, or where its steps ended, and the provider's diagnostic
//! for a failure that may show one. Why a turn failed is the runtime's to
//! say ([`turn_error`](crate::app::session_runtime::turn_error)).

use rho_protocol::{AnswerStop, TurnErrorKind, TurnOutcome};
use rho_sdk::{RunOutcome, StopReason};

use crate::app::session_runtime::failure_kind;

/// The outcome of a turn whose run finished with `outcome`.
pub(crate) fn finished(outcome: &RunOutcome) -> TurnOutcome {
    let text = outcome.text().to_owned();
    let answered = |stop| TurnOutcome::Answered {
        text: text.clone(),
        stop,
    };
    match outcome.stop_reason() {
        StopReason::MaxSteps => TurnOutcome::MaxSteps { text: text.clone() },
        StopReason::EndTurn => answered(AnswerStop::EndTurn),
        StopReason::MaxTokens => answered(AnswerStop::MaxTokens),
        StopReason::Refusal => answered(AnswerStop::Refusal),
        // `StopReason` is non-exhaustive; a reason a newer SDK adds still
        // ends at the model's answer.
        _ => answered(AnswerStop::Unknown),
    }
}

/// The notice that shows a failed turn's provider diagnostic: `None` when no
/// provider error in `error`'s chain has one, or when the turn failed to
/// authenticate, since the provider's details may echo credentials
/// ([`withheld_diagnostic`]).
pub(crate) fn diagnostic_notice(error: &anyhow::Error) -> Option<String> {
    if failure_kind(error) == TurnErrorKind::Authentication {
        return None;
    }
    let diagnostic = provider_diagnostic(error)?;
    Some(format!("provider diagnostic:\n{diagnostic}"))
}

/// The provider diagnostic [`diagnostic_notice`] keeps from clients: that of
/// a turn that failed to authenticate. For the host's own log only, where
/// the person running the daemon can read why the provider refused.
pub(crate) fn withheld_diagnostic(error: &anyhow::Error) -> Option<&str> {
    (failure_kind(error) == TurnErrorKind::Authentication)
        .then(|| provider_diagnostic(error))
        .flatten()
}

/// The diagnostic of the provider error in `error`'s chain, if it has one.
fn provider_diagnostic(error: &anyhow::Error) -> Option<&str> {
    error.chain().find_map(|cause| match cause.downcast_ref() {
        Some(rho_sdk::Error::Provider(provider)) => provider.diagnostic(),
        _ => None,
    })
}

#[cfg(test)]
#[path = "outcome_tests.rs"]
mod tests;
