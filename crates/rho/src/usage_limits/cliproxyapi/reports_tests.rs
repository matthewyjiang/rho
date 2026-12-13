use super::{accounts, report};
use pretty_assertions::assert_eq;

// Covers: sharing a refresh cannot reveal local diagnostics or free-form labels to a device.
// Owner: the monitor's audience projection, independent of refresh leadership.
#[test]
fn mixed_inventory_keeps_local_labels_and_skips_private() {
    use super::super::{
        reading::{Account, Reading},
        Audience, Problem,
    };
    use rho_protocol::{LimitsSection, LimitsSectionId};
    let Ok(report)=report(1,br#"{"groups":[
        {"displayName":"API allowance","buckets":[{"remainingFraction":0.99}]},
        {"displayName":"private","buckets":[{"description":"Vibe Code allowance","remainingFraction":1},{"window":"weekly private","remainingFraction":1}]}
    ]}"#) else {panic!("expected quota")};
    let mut reading = Reading::new();
    reading.skipped.unsupported = 4;
    reading.accounts.push(Account {
        number: 1,
        provider: Some("Mistral"),
        report: Ok(report),
    });
    reading.accounts.push(Account {
        number: 2,
        provider: Some("Claude"),
        report: Err(Problem::Plugin),
    });
    let project = |audience| {
        let mut row = LimitsSection::new(LimitsSectionId::new("test".into()), "test".into());
        reading.clone().publish(&mut row, audience);
        let sample = row.sample.unwrap();
        assert!(sample.partial);
        assert!(!serde_json::to_string(&sample).unwrap().contains("private"));
        sample.windows
    };
    let local = project(Audience::Local);
    assert_eq!(
        local.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
        [
            "Monitor",
            "Mistral 1 / API allowance",
            "Mistral 1 / Vibe Code allowance",
            "Mistral 1 / Window 3",
            "Claude 2"
        ]
    );
    assert!(local[0].note.as_deref().unwrap().starts_with("4 skipped"));
    let device = project(Audience::Device);
    assert_eq!(
        device.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
        [
            "Monitor",
            "Account 1 / Window 1",
            "Account 1 / Window 2",
            "Account 1 / Window 3",
            "Account 2"
        ]
    );
    assert_eq!(
        device[0].note.as_deref(),
        Some("unsupported or ambiguous accounts")
    );
    assert_eq!(device[4].note.as_deref(), Some("unavailable"));
}

// Covers: the proxy resolves the first matching index, even a disabled duplicate.
// Owner: v8 discovery, not UI filtering.
#[test]
fn discover_only_unambiguous_plugin_accounts() {
    let inventory = br#"{"files":[
        {"auth_index":"a","disabled":false,"supports_quota":true,"quota_plugin_id":"ok"},
        {"auth_index":"a","disabled":true},
        {"auth_index":"bad","disabled":"false","quota_plugin_id":"ok"},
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
        (accounts.skipped.ambiguous, accounts.skipped.unsupported),
        (1, 3)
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
    assert!(!summary.partial && summary.windows[0].window.remaining_percent.is_none());
}
