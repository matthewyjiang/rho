use pretty_assertions::assert_eq;
use serde_json::json;

use super::super::{
    bridge::ToolHostBridge,
    call_log::{NestedCallRecord, Unsaid},
    exposure::CodeModeSurface,
};
use super::{
    evaluate_code_mode, format_engine_output, CapturedPrints, EngineLimits, EngineOutput,
    Evaluation,
};

async fn evaluate(source: String, cancellation: rho_sdk::CancellationToken) -> Evaluation {
    let (progress, receiver) = rho_sdk::tool::tool_progress_channel(std::num::NonZeroUsize::MIN);
    drop(receiver);
    let bridge = std::sync::Arc::new(
        ToolHostBridge::new(
            std::sync::Arc::new(CodeModeSurface::default()),
            rho_sdk::tool::ToolContext::new(/*workspace*/ None, cancellation, progress),
        )
        .unwrap(),
    );
    tokio::task::spawn_blocking(move || {
        evaluate_code_mode(&source, bridge, EngineLimits::default())
    })
    .await
    .unwrap()
}

// Covers: JSON indentation must not crowd a complete result out of the byte budget.
// Owner: codemode model-facing output formatting.
#[test]
fn compact_result_fits_after_verbatim_prints() {
    let limit = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
    let suffix = "  before  \n\n{\"rows\":[[\"é  x\\n\",true,null,3]]}";
    let padding = "x".repeat(limit - suffix.len());
    let output = EngineOutput {
        return_value: json!({"rows": [["é  x\n", true, null, 3]]}),
        prints: vec![format!("{padding}  before  ")],
        calls: 0,
        error: None,
    };
    let text = format_engine_output(&output, &Unsaid::default(), limit);
    assert_eq!(text.strip_prefix(&padding), Some(suffix));
}

// Covers: prints and return values share one hard byte cap,
// including UTF-8 boundaries, the notice, and the truncation marker. Failures
// keep their complete diagnostic even when prints consume the entire budget.
// Owner: codemode model-facing output formatting.
#[tokio::test]
async fn engine_output_has_one_total_byte_budget() {
    let limit = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
    let failed = evaluate(
        format!("print(\"é\" * {limit})\nfail(\"boom\")"),
        rho_sdk::CancellationToken::new(),
    )
    .await;
    let diagnostic = format!("{:#}", failed.result.unwrap_err());
    for output in [
        EngineOutput {
            return_value: json!("é".repeat(limit)),
            prints: Vec::new(),
            calls: 0,
            error: None,
        },
        EngineOutput {
            return_value: json!("returned"),
            prints: vec!["é".repeat(limit / 2)],
            calls: 0,
            error: None,
        },
        EngineOutput {
            return_value: serde_json::Value::Null,
            prints: vec!["x".repeat(limit)],
            calls: 0,
            error: None,
        },
        EngineOutput {
            return_value: serde_json::Value::Null,
            prints: failed.prints,
            calls: 0,
            error: Some(diagnostic),
        },
        EngineOutput {
            return_value: serde_json::Value::Null,
            prints: Vec::new(),
            calls: 0,
            error: Some(format!("diagnostic head\n{}", "é".repeat(limit))),
        },
    ] {
        let rendered = format_engine_output(&output, &Unsaid::default(), limit);
        assert!(rendered.len() <= limit, "{} > {limit}", rendered.len());
        if let Some(error) = &output.error {
            assert!(error.lines().count() > 1, "missing Starlark diagnostic");
            let suffix = rendered.rsplit_once("script failed: ").unwrap().1;
            if error.len() <= limit {
                assert_eq!(suffix, error);
                assert!(rendered.ends_with(&format!("\n\nscript failed: {error}")));
                assert!(rendered.starts_with('é'));
            } else {
                let head = suffix
                    .strip_suffix(rho_tools::tool::TRUNCATION_MARKER)
                    .unwrap();
                assert!(error.starts_with(head));
                assert!(head.starts_with("diagnostic head\n"));
            }
        } else if rendered.len() == limit && output.return_value.is_null() {
            assert_eq!(rendered, output.prints[0]);
        } else {
            assert!(rendered.ends_with(rho_tools::tool::TRUNCATION_MARKER));
        }
    }
}

// Covers: print capture bounds allocations before evaluation finishes, including
// empty lines, UTF-8 splits, and discarded tail bytes.
// Owner: codemode evaluator print handler.
#[test]
fn print_capture_bounds_storage_and_preserves_prefix() {
    let limit = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
    for input in [
        vec!["a".to_owned(), "b\nc".to_owned()],
        vec!["x".repeat(limit)],
        vec!["x".repeat(limit + 1)],
        vec!["é".repeat(limit / 2 + 1)],
        vec![String::new(); limit + 2],
        vec!["x".repeat(limit), "tail".repeat(limit)],
    ] {
        let received = input.join("\n");
        let mut capture = CapturedPrints::default();
        for line in &input {
            capture.push(line);
        }
        assert!(capture.retained_bytes <= limit);
        assert!(capture.lines.len() <= limit + 1);
        assert_eq!(capture.received_bytes, received.len());
        let lines = capture.into_lines();
        assert!(lines.join("\n").len() <= limit);
        if received.len() <= limit {
            assert_eq!(lines, input);
        } else {
            let notice = format!(
                "[codemode prints truncated: output byte limit {limit}, received {} bytes]",
                received.len()
            );
            let prefix = super::utf8_prefix(&received, limit - notice.len() - 1);
            assert_eq!(lines.join("\n"), format!("{prefix}\n{notice}"));
        }
    }
}

// Covers: cancelling the parent interrupts pure computation, not just native
// waits. A tick-budget error would mean the evaluator ignored cancellation.
// Owner: codemode evaluator cancellation hook.
#[tokio::test]
async fn parent_cancellation_interrupts_script_without_nested_calls() {
    let cancellation = rho_sdk::CancellationToken::new();
    cancellation.cancel();
    let evaluation = evaluate(
        "total = 0\nfor i in range(10000000):\n    total += i\nresult = total".to_owned(),
        cancellation,
    )
    .await;
    assert_eq!(
        evaluation
            .result
            .unwrap_err()
            .without_diagnostic()
            .to_string(),
        "Evaluation cancelled"
    );
}

// Covers: scripts written as in Python work: `sum` counts bools and keeps
// floats, and tool text that is JSON decodes to native values and back.
// Owner: codemode evaluator globals.
#[tokio::test]
async fn scripts_sum_and_take_json_text_apart() {
    let evaluation = evaluate(
        r#"
rows = json.decode('[{"n": 2, "ok": true}, {"n": 3000000000, "ok": null}, {"n": 0.5, "ok": true}]')
result = {
    "sums": [sum([row["n"] for row in rows]), sum([row["ok"] == True for row in rows]), sum([], 4), sum((1, 2), start=True)],
    "again": json.decode(json.encode(rows)) == rows,
    "text": json.encode({"a": [1, None, "[é\""]}),
}
"#
        .to_owned(),
        rho_sdk::CancellationToken::new(),
    )
    .await;
    assert_eq!(
        evaluation.result.unwrap(),
        json!({
            "sums": [3000000002.5, 2, 4, 4],
            "again": true,
            "text": r#"{"a":[1,null,"[é\""]}"#,
        })
    );
}

// Covers: a script whose JSON or sum is bad, huge or deeply nested ends with
// an error at that step. Without the limits it overflows the stack or fills
// the memory, which ends the process and every session in it.
// Owner: codemode evaluator limits.
#[test]
fn bad_and_oversized_values_end_the_script_where_they_are() {
    // The stack a script has in rho. Cargo's RUST_MIN_STACK gives tests more.
    tokio::runtime::Builder::new_current_thread()
        .thread_stack_size(2 * 1024 * 1024)
        .build()
        .unwrap()
        .block_on(check_bad_and_oversized_values());
}

async fn check_bad_and_oversized_values() {
    let deepest = "t = '[' * 127 + ']' * 127\nresult = json.encode(json.decode(t)) == t";
    let evaluation = evaluate(deepest.to_owned(), rho_sdk::CancellationToken::new()).await;
    assert_eq!(evaluation.result.unwrap(), json!(true));

    let nested = "x = []\nfor _ in range(1000):\n    x = [x]\nprint('before')\n";
    let shared = "x = ['a']\nfor _ in range(40):\n    x = [x, x]\nprint('before')\n";
    for script in [
        "print('before')\njson.decode('{\"a\": oops}')\nprint('after')".to_owned(),
        "print('before')\njson.decode('[1e999]')\nprint('after')".to_owned(),
        "print('before')\njson.decode('[' * 100000)\nprint('after')".to_owned(),
        "t = '[' + '[],' * 400000 + '0]'\nprint('before')\njson.decode(t)\nprint('after')"
            .to_owned(),
        "print('before')\nsum(range(2000000000))\nprint('after')".to_owned(),
        format!("{nested}json.encode(x)\nprint('after')"),
        format!("{nested}call_tool('t', {{'x': x}})\nprint('after')"),
        format!("{nested}result = x"),
        format!("{shared}json.encode(x)\nprint('after')"),
        format!("{shared}result = x"),
    ] {
        let evaluation = evaluate(script.clone(), rho_sdk::CancellationToken::new()).await;
        assert!(evaluation.result.is_err(), "no error: {script}");
        assert_eq!(evaluation.prints, ["before"], "{script}");
    }
}

// Covers: a script that doesn't say that its command still runs, or takes it
// for failed, hides that from the model, which may start it again; or a
// running command hides why another call failed.
// Owner: codemode final model text.
#[test]
fn a_running_command_is_told_whatever_the_script_says() {
    const LINE: &str = "Still running, now process a";
    let call = |command: &str| NestedCallRecord::running("bash", &json!({"command": command}));
    let mut build = call("make");
    build.set_still_running(&format!("stdout:\ncompiling\n\n{LINE}"));
    let mut tests = call("test");
    tests.set_error("1 failed");
    let unsaid = Unsaid::of(&[build, tests]);

    let limit = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
    let output = |prints: &[&str], error: Option<&str>| EngineOutput {
        return_value: serde_json::Value::Null,
        prints: prints.iter().map(|print| (*print).to_owned()).collect(),
        calls: 2,
        error: error.map(str::to_owned),
    };
    let top = format!("in the background: bash make\n{LINE}\n\n");
    let said = format!("make: {LINE}");
    for (output, expected) in [
        (
            output(&[], /*error*/ None),
            format!("{top}(no output; 2 nested tool call(s))\nfailed: bash test\nfirst error:\n1 failed"),
        ),
        (output(&["done"], /*error*/ None), format!("{top}done")),
        (
            output(&[], Some("tests failed")),
            format!("{top}script failed: tests failed"),
        ),
        (output(&[&said], /*error*/ None), said.clone()),
    ] {
        assert_eq!(format_engine_output(&output, &unsaid, limit), expected);
    }
    let long = output(&[&"x".repeat(limit)], /*error*/ None);
    let text = format_engine_output(&long, &unsaid, limit);
    assert!(text.starts_with(&top) && text.len() <= limit);
}
