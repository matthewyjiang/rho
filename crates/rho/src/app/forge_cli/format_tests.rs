use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: every wrong field of an answer is named at once, with what it
// must be: a word the format doesn't have, a missing field, the wrong type
// inside a list, a short commit id, and a number out of range; and what rho
// would ignore, a mistyped name or a word it doesn't know, is told apart.
// Owner: rho forge check
#[test]
fn every_wrong_field_is_named_at_once() {
    let answer = json!({
        "repo": { "owner": "team" },
        "number": -1,
        "title": "Fix login",
        "url": "https://git.example.com/team/app/pulls/12",
        "state": "opened",
        "head_oid": "8f2c1d7",
        "reveiw": "approved",
        "body": null,
        "merge_methods": ["squash", "fast_forward"],
        "checks": [{ "name": "test", "status": "passed" }, { "name": 7, "status": "ok" }],
    });
    let findings = Format::new().hold("detail_output", &answer);

    let fields = |lines: &[String]| -> Vec<String> {
        let mut fields: Vec<String> = lines
            .iter()
            .map(|line| line.split('`').nth(1).unwrap_or_default().to_owned())
            .collect();
        fields.sort();
        fields
    };
    assert_eq!(
        fields(&findings.wrong),
        [
            "checks[1].name",
            "checks[1].status",
            "head_oid",
            "number",
            "repo.name",
            "state",
        ]
    );
    assert_eq!(fields(&findings.ignored), ["merge_methods[1]", "reveiw"]);
    let state = findings.wrong.iter().find(|line| line.contains("`state`"));
    let state = state.unwrap();
    assert!(
        state.contains(r#""draft""#) && state.contains(r#""opened""#),
        "{state}"
    );
}

// Covers: an answer that is right has no findings, `null` for an absent
// field and for a branch without a pull request included, so a check never
// fails an adapter the daemon reads.
// Owner: rho forge check
#[test]
fn a_right_answer_has_no_findings() {
    let format = Format::new();
    let summary = json!({
        "repo": { "owner": "a/b", "name": "app" },
        "number": 12,
        "title": "Fix login",
        "url": "https://git.example.com/a/b/app/pulls/12",
        "state": "draft",
        "rollup": null,
        "head_oid": "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c",
        "updated_at": "2026-12-21T21:22:00.5+01:00",
    });
    for (definition, answer) in [
        ("branch_output", summary),
        ("branch_output", json!(null)),
        (
            "describe_output",
            json!({ "protocol": 1, "name": "Gitea", "verbs": ["detail"] }),
        ),
        (
            "status_output",
            json!({ "accounts": [{ "login": "ana", "active": null }] }),
        ),
    ] {
        assert_eq!(
            format.hold(definition, &answer),
            Findings::default(),
            "{answer}"
        );
    }
}
