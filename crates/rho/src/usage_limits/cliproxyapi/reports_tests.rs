use super::{accounts, report};
use pretty_assertions::assert_eq;

// Covers: the proxy resolves the first matching index, even a disabled duplicate.
// Owner: v8 discovery, not UI filtering.
#[test]
fn discover_only_unambiguous_plugin_accounts() {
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
    assert_eq!(
        accounts
            .targets
            .iter()
            .map(|t| (&*t.index, &*t.plugin))
            .collect::<Vec<_>>(),
        [("f", "quota.v8")]
    );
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
