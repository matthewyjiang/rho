use std::time::Duration;

use super::{Builtin, Problem};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

fn reply(body: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"status_code":200,"body":body.to_string()})).unwrap()
}

// Covers: the management service must only be asked for usage, with proxy-resolved auth.
// Owner: built-in request wire contract, before the shared management transport.
#[test]
fn only_fixed_usage_requests() {
    let Ok(client) = super::super::management_client() else {
        panic!("expected management client")
    };
    for (provider, url, header) in [
        (
            Builtin::Claude,
            "https://api.anthropic.com/api/oauth/usage",
            json!({
                "User-Agent":"claude-cli/2.1.280 (external, cli)",
                "anthropic-beta":"oauth-2025-04-20", "Accept":"application/json",
                "Authorization":"Bearer $TOKEN$", "Content-Type":"application/json"
            }),
        ),
        (
            Builtin::Codex {
                account: Some("account-2".into()),
            },
            "https://chatgpt.com/backend-api/wham/usage",
            json!({
                "User-Agent":"codex-tui/0.149.1 (Mac OS 26.5.2; arm64) iTerm.app/3.6.11 (codex-tui; 0.149.1)",
                "Chatgpt-Account-Id":"account-2",
                "Authorization":"Bearer $TOKEN$", "Content-Type":"application/json"
            }),
        ),
    ] {
        let request = provider
            .request(&client, "https://proxy.invalid/v8/management", "selected")
            .build()
            .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://proxy.invalid/v8/management/requests/api-call"
        );
        let body: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"auth_index":"selected","url":url,"method":"GET","header":header})
        );
    }
}

// Covers: a wrapped denial must not invalidate the monitor; a wrapped 429 must stop it.
// Owner: v8 usage envelope, independent of management HTTP status.
#[test]
fn classify_provider_responses() {
    for status in [401, 403, 500] {
        let bytes =
            json!({"status_code":status,"body":r#"{"seven_day":{"utilization":50}}"#}).to_string();
        assert!(matches!(
            Builtin::Claude.report(1, bytes.as_bytes(), 0),
            Err(Problem::Unavailable)
        ));
    }
    assert!(
        matches!(Builtin::Claude.report(1,br#"{"status_code":429,"header":{"Retry-After":["42"]},"body":""}"#,0),Err(Problem::Throttled(wait)) if wait==Duration::from_secs(42))
    );
}

// Covers: double-counting Fable, confusing it with credits, or publishing unrelated scopes.
// Owner: Claude usage projection.
#[test]
fn one_weekly_fable_meter() {
    let scopes = json!([
        {"kind":"weekly_scoped","percent":99,"scope":{"model":{"display_name":"not fable"}}},
        {"kind":"weekly_scoped","percent":44,"scope":{"model":{"display_name":"Fable"}}},
        {"kind":"weekly_scoped","percent":"75.5","is_active":true,"scope":{"model":{"display_name":"Fable 5"}}}
    ]);
    let missing =
        json!([{"kind":"weekly_scoped","percent":null,"scope":{"model":{"display_name":"Fable"}}}]);
    let legacy = json!({"utilization":42});
    let credits = json!({"utilization":42,"limit_dollars":42});
    for (limits, old, expected) in [
        (scopes, &legacy, Some(24.5)),
        (missing, &legacy, Some(58.0)),
        (Value::Null, &credits, None),
    ] {
        let body = json!({
            "seven_day":{"utilization":0,"resets_at":"2027-01-01T00:00:00Z"},
            "iguana_necktie":old,"limits":limits
        });
        let Ok(report) = Builtin::Claude.report(1, &reply(body), 0) else {
            panic!("expected usage")
        };
        let mut windows = vec![(Some("Weekly"), Some(100.0), Some(1798761600))];
        if let Some(value) = expected {
            windows.push((Some("Weekly Fable"), Some(value), None));
        }
        assert_eq!(
            report
                .windows
                .iter()
                .map(|w| (w.kind, w.window.remaining_percent, w.window.resets_at_unix))
                .collect::<Vec<_>>(),
            windows
        );
    }
}

// Covers: primary may be weekly; reaching a limit does not turn missing measurements into zero.
// Owner: Codex usage projection.
#[test]
fn codex_duration_not_position() {
    let bytes = reply(json!({"rate_limit":{"allowed":false,
        "primary_window":{"limit_window_seconds":"604800","used_percent":"100","reset_at":"1798761600000"},
        "secondary_window":{"limit_window_seconds":18000.0,"used_percent":101,"reset_at":1798761600.0}}}));
    let Ok(report) = (Builtin::Codex { account: None }).report(1, &bytes, 1798761540) else {
        panic!("expected usage")
    };
    assert!(report.partial);
    assert_eq!(
        report
            .windows
            .iter()
            .map(|w| (w.kind, w.window.remaining_percent, w.window.resets_at_unix))
            .collect::<Vec<_>>(),
        [
            (Some("Weekly"), Some(0.0), Some(1798761600)),
            (Some("5-hour"), None, Some(1798761600))
        ]
    );

    let bytes = reply(json!({"rate_limit":{
        "primary_window":[100,18000,1798761600,null],
        "secondary_window":{"limit_window_seconds":18000,"used_percent":25,"reset_at":i64::MAX,"reset_after_seconds":"60.0"}}}));
    let Ok(report) = (Builtin::Codex { account: None }).report(1, &bytes, 1798761540) else {
        panic!("expected partial usage")
    };
    assert!(report.partial);
    assert_eq!(report.windows.len(), 1);
    let window = &report.windows[0].window;
    assert_eq!(window.remaining_percent, Some(75.0));
    assert_eq!(window.resets_at_unix, Some(1798761600));
}
