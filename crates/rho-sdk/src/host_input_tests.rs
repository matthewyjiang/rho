use pretty_assertions::assert_eq;

use super::{HostChoice, HostInputRequest, HostInputResponse, HostQuestion, SelectionMode};

// Covers: hosts cannot attribute changed or unauthorized answers to a timeout.
// Owner: SDK host-input contract.
#[test]
fn timeout_provenance_requires_the_explicit_fallback() {
    use super::HostInputSource;
    let answers = HostInputResponse::new()
        .answer("mode", ["safe"])
        .answer("features", ["a"]);
    let timed = request()
        .with_timeout_fallback(answers.clone(), "Use safe mode")
        .unwrap();
    let fallback = timed.timeout_fallback().unwrap();
    assert_eq!(fallback.source(), HostInputSource::TimeoutFallback);
    timed.validate(fallback).unwrap();
    // Registering a fallback validates its answers, not its previous request's provenance.
    let rebuilt = request()
        .with_timeout_fallback(fallback.clone(), "Reuse the explicit fallback")
        .unwrap();
    assert_eq!(rebuilt.timeout_fallback(), Some(fallback));
    timed.validate(&answers).unwrap();
    assert!(request().validate(fallback).is_err());
    assert!(timed
        .validate(&fallback.clone().answer("mode", ["fast"]))
        .is_err());
    // A fallback offered without a reason is the same fallback, with none.
    let unexplained = request()
        .with_timeout_fallback_without_reason(answers.clone())
        .unwrap();
    assert_eq!(
        (unexplained.timeout_fallback(), unexplained.timeout_reason()),
        (Some(fallback), None)
    );
    for invalid in [
        HostInputResponse::new(),
        answers.clone().answer("unknown", ["a"]),
    ] {
        assert!(request()
            .with_timeout_fallback(invalid.clone(), "Fallback")
            .is_err());
        assert!(request()
            .with_timeout_fallback_without_reason(invalid)
            .is_err());
    }
    assert!(request().with_timeout_fallback(answers, " ").is_err());
}

fn request() -> HostInputRequest {
    HostInputRequest::questionnaire(
        "configure",
        vec![
            HostQuestion::new(
                "mode",
                "mode?",
                vec![
                    HostChoice::new("fast", "Fast"),
                    HostChoice::new("safe", "Safe"),
                ],
                SelectionMode::One,
            )
            .unwrap(),
            HostQuestion::new(
                "features",
                "features?",
                vec![HostChoice::new("a", "A"), HostChoice::new("b", "B")],
                SelectionMode::Many,
            )
            .unwrap(),
        ],
    )
    .unwrap()
}

// Covers: answers must cover every required question with known choices,
// one per single-select question and no duplicates.
// Owner: SDK host-input contract.
#[test]
fn questionnaire_rejects_missing_unknown_duplicate_and_excess_answers() {
    let request = request();
    let cases = [
        (
            "complete typed answers",
            HostInputResponse::new()
                .answer("mode", ["safe"])
                .answer("features", ["a", "b"]),
            true,
        ),
        (
            "missing answer",
            HostInputResponse::new().answer("mode", ["fast"]),
            false,
        ),
        (
            "unknown choice",
            HostInputResponse::new()
                .answer("mode", ["unknown"])
                .answer("features", ["a"]),
            false,
        ),
        (
            "excess single-select answers",
            HostInputResponse::new()
                .answer("mode", ["fast", "safe"])
                .answer("features", ["a"]),
            false,
        ),
        (
            "duplicate choice",
            HostInputResponse::new()
                .answer("mode", ["fast"])
                .answer("features", ["a", "a"]),
            false,
        ),
    ];

    for (case, response, valid) in cases {
        assert_eq!(request.validate(&response).is_ok(), valid, "{case}");
    }
}

#[test]
fn questionnaire_accepts_omitted_optional_questions_and_rejects_unknown_ids() {
    let optional = HostQuestion::new(
        "details",
        "details?",
        vec![HostChoice::new("more", "More")],
        SelectionMode::Many,
    )
    .unwrap()
    .optional();
    let request = HostInputRequest::questionnaire(
        "optional",
        vec![
            HostQuestion::new(
                "mode",
                "mode?",
                vec![HostChoice::new("safe", "Safe")],
                SelectionMode::One,
            )
            .unwrap(),
            optional,
        ],
    )
    .unwrap();

    request
        .validate(&HostInputResponse::new().answer("mode", ["safe"]))
        .unwrap();
    assert!(request
        .validate(
            &HostInputResponse::new()
                .answer("mode", ["safe"])
                .answer("unknown", ["value"]),
        )
        .is_err());
}

#[test]
fn questionnaire_requires_unique_question_ids() {
    let question = HostQuestion::new(
        "same",
        "question",
        vec![HostChoice::new("yes", "Yes")],
        SelectionMode::One,
    )
    .unwrap();

    assert!(
        HostInputRequest::questionnaire("duplicate", vec![question.clone(), question]).is_err()
    );
}

// Covers: a questionnaire keeps the reason it was given, and a blank one
// leaves it without a reason, so no host shows an empty line for it.
// Owner: SDK host-input contract.
#[test]
fn a_blank_reason_leaves_the_questionnaire_without_one() {
    let reasons = ["staging is down", "  \n"].map(|reason| request().with_reason(reason));

    assert_eq!(
        reasons.each_ref().map(HostInputRequest::reason),
        [Some("staging is down"), None]
    );
}
