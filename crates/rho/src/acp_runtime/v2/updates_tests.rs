use super::*;
use pretty_assertions::assert_eq;

// Covers: how a v2 turn's stop reason classifies the run. A reason v1 also
// has keeps its v1 meaning and label; an `error` stop fails with the agent's
// message; an absent reason is an ordinary end; and a local cancel stays
// Stopped whatever the agent reports.
// Owner: protocol stop-reason classification.
#[test]
fn v2_stop_reasons_classify_the_turn() {
    let failed = || {
        let mut error = v2::Error::internal_error();
        error.message = "model overloaded".into();
        v2::StopReason::Error(v2::ErrorStopReason::new().error(error))
    };
    let cases = [
        (
            None,
            false,
            (
                TurnClassification::Success,
                Some(v1::StopReason::EndTurn),
                None,
            ),
        ),
        (
            Some(v2::StopReason::MaxTokens),
            false,
            (
                TurnClassification::Failure {
                    subtype: "max_tokens",
                },
                Some(v1::StopReason::MaxTokens),
                None,
            ),
        ),
        (
            Some(failed()),
            false,
            (
                TurnClassification::Failure { subtype: "error" },
                None,
                Some("acp: the agent's turn failed: model overloaded".to_owned()),
            ),
        ),
        (
            Some(failed()),
            true,
            (TurnClassification::Stopped, None, None),
        ),
        (
            Some(v2::StopReason::EndTurn),
            true,
            (
                TurnClassification::Stopped,
                Some(v1::StopReason::EndTurn),
                None,
            ),
        ),
    ];
    for (stop, cancelled_by_us, expected) in cases {
        let end = TurnEnd::of(stop.as_ref(), cancelled_by_us);
        assert_eq!(
            (end.classification, end.reason, end.detail),
            expected,
            "{stop:?}"
        );
    }
}
