use pretty_assertions::assert_eq;

use super::{parse_print_output, UsageProbeError};
use crate::usage_limits::UsageFailure;

/// `result` from `claude-agent-acp --cli -p /usage --output-format json`
/// (adapter 0.114.0), with a session row added in the same format.
const USAGE_TEXT: &str = "You are currently using your subscription to power your Claude Code usage\n\nCurrent session: 12% used · resets in 3h 20m\nCurrent week (all models): 76% used · resets Dec 5, 10am (America/New_York)\nCurrent week (Fable): 0% used · resets Dec 5, 10am (America/New_York)";

fn print_json(is_error: bool, local_command: Option<&str>, result: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": is_error,
        "local_command": local_command,
        "result": result,
    }))
    .unwrap()
}

/// Window keys with used fractions, or the error kind with its reason.
type Outcome = Result<Vec<(String, Option<f64>)>, (&'static str, UsageFailure)>;

/// What one print-mode output became.
fn outcome(stdout: &[u8]) -> Outcome {
    match parse_print_output(stdout, /*now_unix*/ 1_700_000_000) {
        Ok(state) => Ok(state
            .sorted_windows()
            .into_iter()
            .map(|window| (window.info.window_key().to_owned(), window.info.utilization))
            .collect()),
        Err(error) => {
            let kind = match &error {
                UsageProbeError::Run(_) => "Run",
                UsageProbeError::NotLocal(_) => "NotLocal",
                UsageProbeError::RefreshFailed { .. } => "RefreshFailed",
                UsageProbeError::Unparseable(_) => "Unparseable",
                UsageProbeError::Auth(_) => "Auth",
            };
            Err((kind, error.failure()))
        }
    }
}

// Covers: the print-mode panel maps onto stream window keys; a model answer,
// a failed or throttled refresh, and unreadable output are errors with the
// right `/limits` reason instead of stale or invented windows.
// Owner: pure unit
#[test]
fn print_output_classification() {
    let throttled =
        format!("{USAGE_TEXT}\nShowing last-known usage (rate limited — try again in a moment)");
    let failed = format!("{USAGE_TEXT}\nFailed to load usage data: response error");
    let cases: Vec<(&str, Vec<u8>, _)> = vec![
        (
            "live panel",
            print_json(false, Some("usage"), USAGE_TEXT),
            Ok(vec![
                ("five_hour".to_owned(), Some(0.12)),
                ("seven_day".to_owned(), Some(0.76)),
                ("seven_day_fable".to_owned(), Some(0.0)),
            ]),
        ),
        (
            "model answered instead",
            print_json(false, None, "Here is your usage"),
            Err(("NotLocal", UsageFailure::Other)),
        ),
        (
            "command errored",
            print_json(true, Some("usage"), "Not logged in"),
            Err(("NotLocal", UsageFailure::Other)),
        ),
        (
            "throttled refresh",
            print_json(false, Some("usage"), &throttled),
            Err(("RefreshFailed", UsageFailure::RateLimited)),
        ),
        (
            "failed refresh",
            print_json(false, Some("usage"), &failed),
            Err(("RefreshFailed", UsageFailure::Other)),
        ),
        (
            "no windows",
            print_json(false, Some("usage"), "You are using an API key"),
            Err(("Unparseable", UsageFailure::Other)),
        ),
        (
            "not json",
            b"Error: unknown option".to_vec(),
            Err(("Unparseable", UsageFailure::Other)),
        ),
    ];
    for (name, stdout, expected) in cases {
        assert_eq!(outcome(&stdout), expected, "{name}");
    }
}
