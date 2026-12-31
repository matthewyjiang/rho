use super::{accounts, report};
use pretty_assertions::assert_eq;

// Covers: the proxy resolves the first matching index, even a disabled duplicate.
// Owner: v8 discovery, not UI filtering.
#[test]
fn discover_only_unambiguous_plugin_accounts() {
    assert!(accounts(br#"{"files":[],"error":"unavailable"}"#).is_err());
    assert!(accounts(br#"[[],null,null,null]"#).is_err());
    let inventory = br#"{"files":[
        {"auth_index":"a","disabled":false,"supports_quota":true,"quota_plugin_id":"ok"},
        {"auth_index":"a","disabled":true},
        {"auth_index":"bad","disabled":"false","quota_plugin_id":"ok","supports_quota":true},
        {"auth_index":"b","disabled":false,"supports_quota":true,"quota_probe":{}},
        {"auth_index":"c","disabled":false,"supports_quota":true,"quota_plugin_id":"../bad"},
        {"auth_index":"d","disabled":false,"supports_quota":true,"quota_plugin_id":"ok","requires_sign_in":true},
        {"auth_index":"e","disabled":false,"supports_quota":true,"quota_plugin_id":"ok","status":"disabled"},
        {"metadata":{"noise":[1,2,3,{"other":false}]},"auth_index":"f","disabled":false,"supports_quota":true,"quota_plugin_id":"quota.v8","unavailable":true,"runtime_only":true}
    ]}"#;
    let dense = format!(
        r#"{{"files":[{}{{"auth_index":"first","disabled":false,"supports_quota":true,"quota_plugin_id":"ok"}},{{"auth_index":"first","disabled":true}}]}}"#,
        "0,".repeat(10000)
    );
    let Ok(invalid) = accounts(dense.as_bytes()) else {
        panic!("expected unambiguous inventory")
    };
    assert!(invalid.skipped.ambiguous == 1 && invalid.targets.is_empty());
    let Ok(accounts) = accounts(inventory) else {
        panic!("expected discovery")
    };
    assert_eq!(
        (
            accounts.skipped.ambiguous,
            accounts.skipped.unsupported,
            accounts.skipped.invalid
        ),
        (1, 2, 1)
    );
    assert_eq!(accounts.targets.len(), 1);
    let target = &accounts.targets[0];
    assert_eq!(target.index, "f");
    assert!(matches!(&target.route,super::Route::Plugin {id,..} if id=="quota.v8"));
}

// Covers: a bad meter cannot erase its siblings or become an exhausted limit.
// Owner: projection from the v8 normalized report.
#[test]
fn keep_unknown_separate_from_zero_and_summary() {
    let Ok(sample) = report(
        1,
        br#"{"groups":[{"buckets":[
        {"remainingFraction":0}, {"remainingFraction":"0"}, {"remainingFraction":1.2},
        {"resetTime":"1970-01-01T00:01:00Z"}, {"remainingFraction":0.25,"resetTime":"bad"}
    ]}]}"#,
    ) else {
        panic!("expected partial windows")
    };
    assert!(sample.partial);
    assert_eq!(
        sample
            .windows
            .iter()
            .map(|w| (w.window.remaining_percent, w.window.resets_at_unix))
            .collect::<Vec<_>>(),
        [
            (Some(0.0), None),
            (None, None),
            (None, None),
            (None, Some(60)),
            (Some(25.0), None)
        ]
    );
    for body in [
        r#"{"summary":false}"#,
        r#"{"summary":null}"#,
        r#"{"serverTimeOffsetMs":"0"}"#,
        r#"{"subscription":[]}"#,
    ] {
        assert!(report(1, body.as_bytes()).is_err());
    }
    let Ok(summary) = report(1, br#"{"summary":[{"key":"bill","value":100}]}"#) else {
        panic!("expected empty report")
    };
    assert!(!summary.partial && summary.windows.is_empty());
}

// Covers: select exactly one trusted route; never send an ambiguous header or guessed plugin.
// Owner: v8 inventory projection, also used by setup.
#[test]
fn builtin_routes_require_consistent_selectors() {
    use super::{Builtin, Route};
    let inventory=br#"{"files":[
        {"auth_index":"a","disabled":false,"type":"claude"},
        {"auth_index":"b","disabled":false,"provider":"codex","id_token":{"chatgpt_account_id":"acct-2"}},
        {"auth_index":"c","disabled":false,"provider":"claude","supports_quota":true,"quota_plugin_id":"custom"},
        {"auth_index":"d","disabled":false,"provider":"codex","id_token":{"chatgpt_account_id":"$TOKEN$"}},
        {"auth_index":"e","disabled":false,"provider":"codex","chatgpt_account_id":"one","id_token":{"chatgpt_account_id":"two"}},
        {"auth_index":"f","disabled":false,"type":"codex","provider":"claude"},
        {"auth_index":"g","disabled":false,"provider":"claude","account_type":"api_key"},
        {"auth_index":"h","disabled":false,"provider":"claude"},
        {"auth_index":"h","disabled":true},
        {"auth_index":"i","disabled":false,"provider":"codex","id_token":"not a claim object"},
        {"auth_index":"j","disabled":false,"provider":"codex","requires_sign_in":true},
        {"auth_index":"k","disabled":false,"provider":"codex","quota_plugin_id":"../bad"}
    ]}"#;
    let Ok(accounts) = accounts(inventory) else {
        panic!("expected inventory")
    };
    let routes = accounts
        .targets
        .iter()
        .map(|t| {
            (
                &*t.index,
                match &t.route {
                    Route::Builtin(Builtin::Claude(_)) => "claude",
                    Route::Builtin(Builtin::Codex { account }) => account.as_deref().unwrap(),
                    Route::Plugin { id, .. } => id,
                },
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(routes, [("a", "claude"), ("b", "acct-2"), ("c", "custom")]);
    assert_eq!(
        (accounts.skipped.invalid, accounts.skipped.ambiguous),
        (6, 1)
    );
}
