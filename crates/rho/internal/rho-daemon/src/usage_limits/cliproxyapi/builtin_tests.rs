use std::time::Duration;

use super::{Builtin, ClaudeTier, Problem};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

fn reply(body: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"status_code":200,"body":body.to_string()})).unwrap()
}

// Covers: saved Claude metadata must agree, and an estimate cannot cross quota scopes.
// Owner: built-in route from v8 inventory to usage meters.
#[test]
fn claude_weights_depend_on_tier_and_window() {
    use super::super::reports::{accounts, Route};
    use rho_protocol::LimitsProxyKind::{FiveHour, Weekly, WeeklyFable};

    let usage = reply(json!({
        "five_hour":{"utilization":100}, "seven_day":{"utilization":45.5},
        "limits":[{"kind":"weekly_scoped","percent":23,"scope":{"model":{"display_name":"Fable"}}}]
    }));
    for (metadata, short, weekly, fable) in [
        (
            r#""organization_type":"claude_pro","rate_limit_tier":"default_claude_pro""#,
            Some(1),
            Some(1),
            None,
        ),
        (
            r#""organization_type":"claude_max","rate_limit_tier":"default_claude_max_5x""#,
            Some(5),
            Some(5),
            Some(1),
        ),
        (
            r#""organization_type":"claude_max","rate_limit_tier":"default_claude_max_20x""#,
            None,
            Some(10),
            Some(2),
        ),
        (r#""organization_type":"claude_max""#, None, None, None),
        (
            r#""organization_type":"claude_pro","rate_limit_tier":"default_claude_max_5x""#,
            None,
            None,
            None,
        ),
        (
            r#""organization_type":"claude_max","rate_limit_tier":[],"rate_limit_tier":"default_claude_max_5x""#,
            None,
            None,
            None,
        ),
    ] {
        let listing = format!(
            r#"{{"files":[{{"auth_index":"a","disabled":false,"type":"claude",{metadata}}}]}}"#
        );
        let Ok(accounts) = accounts(listing.as_bytes()) else {
            panic!("lost inventory")
        };
        let Route::Builtin(route) = &accounts.targets[0].route else {
            panic!("lost route")
        };
        let Ok(report) = route.report(1, &usage, 0) else {
            panic!("lost usage")
        };
        assert_eq!(
            report
                .windows
                .iter()
                .map(|w| (
                    w.kind.scope(),
                    w.estimated_weight.map(|n| n.get()),
                    w.window.remaining_percent
                ))
                .collect::<Vec<_>>(),
            [
                (Some(FiveHour), short, Some(0.0)),
                (Some(Weekly), weekly, Some(54.5)),
                (Some(WeeklyFable), fable, Some(77.0))
            ]
        );
    }
}

// Covers: only recognized Codex plans with a unique weekly window get a weight.
// Owner: Codex usage projection.
#[test]
fn codex_requires_an_unambiguous_weekly_plan() {
    let codex = Builtin::Codex { account: None };
    let valid = reply(json!({"plan_type":"prolite", "rate_limit": {
        "primary_window":false, "secondary_window":{"limit_window_seconds":604800,"used_percent":30}
    }}));
    let Ok(report) = codex.report(1, &valid, 0) else {
        panic!("lost sibling")
    };
    assert!(report.partial);
    assert_eq!(report.windows[0].estimated_weight.map(|n| n.get()), Some(5));
    for raw in [
        r#"{"primary_window":{"used_percent":30,"limit_window_seconds":18000,"limit_window_seconds":604800}}"#,
        r#"{"primary_window":null,"primary_window":{"used_percent":30,"limit_window_seconds":604800}}"#,
        r#"{"primary_window":{"used_percent":30,"limit_window_seconds":604800},"secondary_window":{"used_percent":20,"usedPercent":55,"limitWindowSeconds":604800}}"#,
    ] {
        let body = format!(r#"{{"plan_type":"prolite","rate_limit":{raw}}}"#);
        let wire = serde_json::to_vec(&json!({"status_code":200,"body":body})).unwrap();
        let Ok(report) = codex.report(1, &wire, 0) else {
            panic!("lost usage")
        };
        let meter = &report.windows[0];
        assert_eq!(
            (
                meter.window.remaining_percent,
                meter.kind.scope(),
                meter.estimated_weight
            ),
            (Some(70.0), None, None)
        );
    }
    for (plan, second, expected) in [
        (json!({"plan_type":"prolite"}), 18000, Some(5)),
        (json!({"plan_type":"plus"}), 18000, Some(1)),
        (json!({"plan_type":"pro"}), 18000, Some(10)),
        (json!({"plan_type":"promax"}), 18000, None),
        (json!({"plan_type":"Pro 200"}), 18000, None),
        (json!({}), 18000, None),
        (
            json!({"plan_type":"prolite","planType":"plus"}),
            18000,
            None,
        ),
        (json!({"plan_type":{}}), 18000, None),
        (json!({"plan_type":"prolite"}), 604800, None),
    ] {
        let mut body = plan;
        body["rate_limit"] = json!({
            "primary_window":{"limit_window_seconds":604800,"used_percent":100},
            "secondary_window":{"limit_window_seconds":second,"used_percent":20}
        });
        let Ok(report) = codex.report(1, &reply(body), 0) else {
            panic!("lost usage")
        };
        assert_eq!(
            report
                .windows
                .iter()
                .map(|w| (
                    w.kind.scope().is_some(),
                    w.estimated_weight.map(|n| n.get())
                ))
                .collect::<Vec<_>>(),
            [(second != 604800, expected), (second != 604800, None)]
        );
    }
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
            Builtin::Claude(ClaudeTier::Unknown),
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
            Builtin::Claude(ClaudeTier::Unknown).report(1, bytes.as_bytes(), 0),
            Err(Problem::Unavailable)
        ));
    }
    assert!(
        matches!(Builtin::Claude(ClaudeTier::Unknown).report(1,br#"{"status_code":429,"header":{"Retry-After":["42"]},"body":""}"#,0),Err(Problem::Throttled(wait)) if wait==Duration::from_secs(42))
    );
}

// Covers: double-counting Fable, confusing it with credits, or publishing unrelated scopes.
// Owner: Claude usage projection.
#[test]
fn one_weekly_fable_meter() {
    use rho_protocol::LimitsProxyKind::{Weekly, WeeklyFable};
    let claude = Builtin::Claude(ClaudeTier::Max5);
    let ambiguous = r#"{"limits":[{"kind":"weekly_scoped","scope":{"model":{"display_name":"Other","display_name":"Fable"}},"percent":20}]}"#;
    let wire = serde_json::to_vec(&json!({"status_code":200,"body":ambiguous})).unwrap();
    let Ok(report) = claude.report(1, &wire, 0) else {
        panic!("lost reading")
    };
    let meter = &report.windows[0];
    assert_eq!((meter.kind.scope(), meter.estimated_weight), (None, None));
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
        (scopes, &legacy, Some((Some(WeeklyFable), Some(1), 24.5))),
        (missing, &legacy, Some((None, None, 58.0))),
        (Value::Null, &credits, None),
    ] {
        let body = json!({
            "seven_day":{"utilization":0,"resets_at":"2027-01-01T00:00:00Z"},
            "iguana_necktie":old,"limits":limits
        });
        let Ok(report) = claude.report(1, &reply(body), 0) else {
            panic!("expected usage")
        };
        let mut windows = vec![(
            Some("Weekly"),
            Some(Weekly),
            Some(5),
            Some(100.0),
            Some(1798761600),
        )];
        if let Some((kind, weight, value)) = expected {
            windows.push((Some("Weekly Fable"), kind, weight, Some(value), None));
        }
        assert_eq!(
            report
                .windows
                .iter()
                .map(|w| (
                    w.kind.label(),
                    w.kind.scope(),
                    w.estimated_weight.map(|n| n.get()),
                    w.window.remaining_percent,
                    w.window.resets_at_unix
                ))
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
        "secondary_window":{"limit_window_seconds":18000.0,"used_percent":101,"reset_at":1798761600.5}}}));
    let Ok(report) = (Builtin::Codex { account: None }).report(1, &bytes, 1798761540) else {
        panic!("expected usage")
    };
    assert!(report.partial);
    assert_eq!(
        report
            .windows
            .iter()
            .map(|w| (
                w.kind.label(),
                w.window.remaining_percent,
                w.window.resets_at_unix
            ))
            .collect::<Vec<_>>(),
        [
            (Some("Weekly"), Some(0.0), Some(1798761600)),
            (Some("5-hour"), None, Some(1798761600))
        ]
    );

    let bytes = reply(json!({"rate_limit":{
        "primary_window":[100,18000,1798761600,null],
        "secondary_window":{"limit_window_seconds":18000,"used_percent":25,"reset_at":i64::MAX,"reset_after_seconds":"60.5"}}}));
    let Ok(report) = (Builtin::Codex { account: None }).report(1, &bytes, 1798761540) else {
        panic!("expected partial usage")
    };
    assert!(report.partial);
    assert_eq!(report.windows.len(), 1);
    let window = &report.windows[0].window;
    assert_eq!(window.remaining_percent, Some(75.0));
    assert_eq!(window.resets_at_unix, Some(1798761600));
}
