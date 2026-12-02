use pretty_assertions::assert_eq;

use super::{parse_print_output, UsageProbeError};

/// `result` from `claude-agent-acp --cli -p /usage --output-format json`
/// (adapter 0.114.0), with a session row added in the same format.
const USAGE_TEXT: &str = "You are currently using your subscription to power your Claude Code usage\n\nCurrent session: 12% used · resets 3pm (America/New_York)\nCurrent week (all models): 76% used · resets Dec 5, 10am (America/New_York)\nCurrent week (Fable): 0% used · resets Dec 5, 10am (America/New_York)";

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

/// What one print-mode output became: window keys with used fractions, or
/// the error kind.
fn outcome(stdout: &[u8]) -> Result<Vec<(String, Option<f64>)>, &'static str> {
    match parse_print_output(stdout, /*now_unix*/ 1_700_000_000) {
        Ok(state) => Ok(state
            .sorted_windows()
            .into_iter()
            .map(|window| (window.info.window_key().to_owned(), window.info.utilization))
            .collect()),
        Err(error) => Err(match error {
            UsageProbeError::Run(_) => "Run",
            UsageProbeError::NotLocal(_) => "NotLocal",
            UsageProbeError::Unparseable(_) => "Unparseable",
            UsageProbeError::Auth(_) => "Auth",
        }),
    }
}

// Covers: the print-mode panel maps onto stream window keys; a model answer,
// a failed command, and output without numbers are errors instead of
// invented windows.
// Owner: pure unit
#[test]
fn print_output_classification() {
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
            Err("NotLocal"),
        ),
        (
            "command errored",
            print_json(true, Some("usage"), "Not logged in"),
            Err("Run"),
        ),
        (
            // Claude prints only the plan line when it has no numbers at all.
            "no windows",
            print_json(
                false,
                Some("usage"),
                "You are currently using your subscription to power your Claude Code usage",
            ),
            Err("Unparseable"),
        ),
        (
            "not json",
            b"Error: unknown option".to_vec(),
            Err("Unparseable"),
        ),
    ];
    for (name, stdout, expected) in cases {
        assert_eq!(outcome(&stdout), expected, "{name}");
    }
}
