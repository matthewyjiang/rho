use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;
use crate::{
    forge_adapter::{CustomId, Label, OrLater, Timestamp},
    watch_adapter::{
        AdapterError, ConfigField, FailureKind, FieldType, Id, Item, ItemField, ItemState, WaitFor,
        FLOWS_MAX, LINE_MAX_CHARS, NODES_MAX, TEXT_MAX_CHARS, VERSIONS_MAX,
    },
};

fn id(text: &str) -> Id {
    text.to_owned().try_into().expect("an id")
}

fn name(text: &str) -> CustomId {
    text.to_owned().try_into().expect("a name")
}

fn label(text: &str) -> Label {
    text.to_owned().try_into().expect("a label")
}

fn listing(answer: &Value) -> Result<Listing, AnswerError> {
    read_listing(answer.to_string().as_bytes())
}

/// An answer with one item, whose `fields` are added or replaced.
fn item(fields: Value) -> Value {
    json!({ "items": [with(json!({ "id": "7", "title": "Crash", "state": "open" }), fields)] })
}

/// An answer with one flow, whose `fields` are added or replaced.
fn flow(fields: Value) -> Value {
    let flow = json!({ "id": "ci", "title": "ci", "nodes": [] });
    json!({ "items": [], "flows": [with(flow, fields)] })
}

/// An answer with the flow of one node, whose `fields` are added or replaced.
fn node(fields: Value) -> Value {
    let node = json!({ "id": "test", "name": "test", "state": "running" });
    flow(json!({ "nodes": [with(node, fields)] }))
}

fn with(mut object: Value, fields: Value) -> Value {
    let Value::Object(fields) = fields else {
        panic!("fields are an object");
    };
    object.as_object_mut().expect("an object").extend(fields);
    object
}

// Covers: an adapter that gives only the required fields, or `null` for the
// rest, is understood the same way, and never as one that listed everything.
// Owner: watch adapter reader.
#[test]
fn absent_and_null_fields_take_their_defaults() {
    let expected = Listing {
        items: Some(vec![Item {
            id: id("7"),
            title: "Crash".to_owned(),
            state: ItemState::Open,
            severity: None,
            revision: None,
            url: None,
            at: None,
            failed_at: None,
            text: None,
            node: None,
            fields: BTreeMap::new(),
        }]),
        flows: None,
        complete: false,
        cursor: None,
        more: false,
        unchanged: false,
        warning: None,
    };
    let absent = item(json!({}));
    let null = with(
        item(json!({
            "severity": null, "revision": null, "url": null, "at": null, "failed_at": null,
            "text": null,
            "node": null, "fields": null,
        })),
        json!({
            "flows": null, "complete": null, "cursor": null, "more": null,
            "unchanged": null, "warning": null, "error": null,
        }),
    );
    let null_value = item(json!({ "fields": { "labels": null } }));
    for answer in [absent, null, null_value] {
        assert_eq!(listing(&answer), Ok(expected.clone()));
    }

    let null = node(json!({
        "after": null, "group": null, "version": null, "behind": null, "last_passed": null, "note": null,
        "at": null, "started_at": null, "progress": null, "url": null, "wait": null,
        "next": null, "optional": null, "attempt": null, "counts": null,
    }));
    assert_eq!(listing(&null), listing(&node(json!({}))));
    assert_eq!(
        listing(&flow(
            json!({ "url": null, "at": null, "state": null, "note": null, "versions": null })
        )),
        listing(&flow(json!({})))
    );
}

// Covers: what an adapter says about a run and its stages gets through whole:
// what each stage holds, what waits before it, and for whom. The shapes are
// those of a CI run and of a deployment on a public forge.
// Owner: watch adapter reader.
#[test]
fn a_flow_keeps_all_it_says() {
    let answer = json!({
        "items": [{
            "id": "ci.yml@main/push", "title": "ci failed", "state": "failing",
            "severity": "high", "revision": "812.2",
            "url": "https://git.example.com/team/app/actions/runs/812",
            "at": "2026-12-24T00:41:00Z", "text": "test (arm)\n3 of 812 failed",
            "node": { "flow": "ci", "node": "test (arm)" },
            "fields": { "run": 812, "commit": "8f2c1d7", "scheduled": false },
        }, {
            // Its run failed, was run again and passed, all since the last read.
            "id": "docs.yml@main/push", "title": "docs passed", "state": "passing",
            "at": "2026-12-24T00:52:00Z", "failed_at": "2026-12-24T00:38:00Z",
        }],
        "flows": [
            {
                "id": "ci", "title": "ci", "state": "failed", "note": "One job failed",
                "url": "https://git.example.com/team/app/actions/runs/812",
                "at": "2026-12-24T00:41:00Z",
                "nodes": [
                    { "id": "build", "name": "build", "state": "passed" },
                    { "id": "test (x86)", "name": "test (x86)", "state": "passed",
                      "group": "test", "after": ["build"], "counts": { "passed": 4, "skipped": 1 } },
                    { "id": "test (arm)", "name": "test (arm)", "state": "failed",
                      "group": "test", "after": ["build"], "note": "3 of 812 tests failed",
                      "attempt": 2, "started_at": "2026-12-24T00:31:00.5Z",
                      "at": "2026-12-24T00:41:00+01:00" },
                    { "id": "docs", "name": "docs", "state": "failed", "optional": true },
                    { "id": "ship", "name": "ship", "state": "blocked", "after": ["test"] },
                ],
            },
            {
                "id": "deploy", "title": "app",
                "versions": [
                    { "id": "8f2c1d7b", "label": "8f2c1d7", "title": "Raise the pool size",
                      "author": "ana", "at": "2026-12-23T17:29:25Z",
                      "url": "https://git.example.com/team/app/commit/8f2c1d7b" },
                    { "id": "1444e70a" },
                ],
                "nodes": [
                    { "id": "staging", "name": "staging", "state": "running",
                      "version": "8f2c1d7b", "last_passed": "1444e70a", "progress": 0.25 },
                    { "id": "prod", "name": "production", "state": "passed",
                      "version": "1444e70a", "behind": 21, "after": ["staging"],
                      "next": {
                          "state": "approval", "version": "8f2c1d7b",
                          "note": "16 versions wait here", "at": "2026-12-23T17:29:25Z",
                          "wait": { "for": "person", "who": ["ana", "ben"], "want": 2, "have": 1 },
                      } },
                    { "id": "eu", "name": "Europe", "state": "waiting", "after": ["prod"],
                      "wait": { "for": "window", "what": "weekdays", "until": "2026-12-28T08:00:00Z" } },
                ],
            },
        ],
        "complete": true, "more": true, "cursor": "page:2", "warning": "No run of nightly.yml",
    });
    let read = listing(&answer).expect("a listing");
    let mut written = serde_json::to_value(&read).expect("JSON");
    // What is written says each default, which an adapter leaves out.
    drop_defaults(&mut written);
    assert_eq!(written, answer);
}

fn drop_defaults(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|name, value| {
                let empty = value.as_array().is_some_and(Vec::is_empty);
                let no = *value == json!(false) && name != "scheduled";
                !empty && !no
            });
            fields.values_mut().for_each(drop_defaults);
        }
        Value::Array(values) => values.iter_mut().for_each(drop_defaults),
        _ => {}
    }
}

// Covers: the person who writes an adapter is told which field is wrong, for
// a wrong value, for one over its limit, and for a rule between fields.
// Owner: watch adapter reader.
#[test]
fn a_wrong_answer_names_its_field() {
    let numbered = |count: usize, of: fn(String) -> Value| -> Vec<Value> {
        (0..count).map(|index| of(index.to_string())).collect()
    };
    let bare_node = |id: String| json!({ "id": id, "name": id, "state": "passed" });
    let bare_flow = |id: String| json!({ "id": id, "title": id, "nodes": [] });
    let bare_version = |id: String| json!({ "id": id });
    let twice = json!([
        { "id": "7", "title": "a", "state": "open" },
        { "id": "7", "title": "b", "state": "open" },
    ]);
    let listings = [
        ("items[0].state", item(json!({ "state": "opened" }))),
        ("items[0].severity", item(json!({ "severity": "urgent" }))),
        ("items[0].id", item(json!({ "id": 7 }))),
        ("items[0].id", item(json!({ "id": "" }))),
        ("items[0].id", item(json!({ "id": "x".repeat(257) }))),
        (
            "items[0].url",
            item(json!({ "url": "javascript:alert(1)" })),
        ),
        ("items[0].at", item(json!({ "at": "yesterday" }))),
        (
            "items[0].failed_at",
            item(json!({ "failed_at": "yesterday" })),
        ),
        (
            "items[0].node.node",
            item(json!({ "node": { "flow": "ci", "node": 1 } })),
        ),
        (
            "items[0].fields.labels",
            item(json!({ "fields": { "labels": ["bug"] } })),
        ),
        ("items[1].id", json!({ "items": twice })),
        // An empty answer isn't "nothing is there".
        ("items", json!({})),
        ("items", json!({ "items": null, "complete": true })),
        (
            "error",
            json!({ "items": [], "error": { "kind": "failed", "message": "down" } }),
        ),
        ("cursor", json!({ "items": [], "more": true })),
        (
            "cursor",
            json!({ "items": [], "cursor": "x".repeat(65_537) }),
        ),
        (
            "unchanged",
            with(item(json!({})), json!({ "unchanged": true })),
        ),
        (
            "unchanged",
            with(flow(json!({})), json!({ "unchanged": true })),
        ),
        (
            "unchanged",
            json!({ "unchanged": true, "more": true, "cursor": "2" }),
        ),
        (
            "flows",
            json!({ "items": [], "flows": numbered(FLOWS_MAX + 1, bare_flow) }),
        ),
        (
            "flows[1].id",
            json!({ "items": [], "flows": [bare_flow("a".into()), bare_flow("a".into())] }),
        ),
        (
            "flows[0].versions",
            flow(json!({ "versions": numbered(VERSIONS_MAX + 1, bare_version) })),
        ),
        (
            "flows[0].versions[1].id",
            flow(json!({ "versions": [{ "id": "a" }, { "id": "a" }] })),
        ),
        (
            "flows[0].nodes",
            flow(json!({ "nodes": numbered(NODES_MAX + 1, bare_node) })),
        ),
        (
            "flows[0].nodes[1].id",
            flow(json!({ "nodes": [bare_node("a".into()), bare_node("a".into())] })),
        ),
        (
            "flows[0].nodes[0].state",
            node(json!({ "state": "success" })),
        ),
        (
            "flows[0].nodes[0].progress",
            node(json!({ "progress": 40 })),
        ),
        ("flows[0].nodes[0].attempt", node(json!({ "attempt": 0 }))),
        (
            "flows[0].nodes[0].next.state",
            node(json!({ "next": { "state": "manual" } })),
        ),
        (
            "flows[0].nodes[0].wait.until",
            node(json!({ "wait": { "for": "time", "until": "soon" } })),
        ),
        (
            "flows[0].nodes[0].after[0]",
            node(json!({ "after": ["gone"] })),
        ),
        (
            "flows[0].nodes[0].after",
            node(json!({ "after": ["test"] })),
        ),
    ];
    for (index, (field, answer)) in listings.into_iter().enumerate() {
        let error = listing(&answer).expect_err("the answer is wrong");
        assert_eq!(error.field.as_deref(), Some(field), "case {index}: {error}");
    }
    // A key that is no state: the map it is in.
    let error = listing(&node(json!({ "counts": { "ok": 3 } }))).expect_err("no such state");
    assert!(error
        .field
        .is_some_and(|field| field.starts_with("flows[0].nodes[0].counts")));

    let field = |name: &str| json!({ "name": name, "label": "Label" });
    let descriptions = [
        ("protocol", json!({ "protocol": 2, "name": 1 })),
        ("name", json!({ "protocol": 1, "name": "" })),
        (
            "config[0].name",
            json!({ "protocol": 1, "name": "W", "config": [field("My project")] }),
        ),
        (
            "config[1].name",
            json!({ "protocol": 1, "name": "W", "config": [field("a"), field("a")] }),
        ),
        (
            "fields[1].name",
            json!({ "protocol": 1, "name": "W", "fields": [field("a"), field("a")] }),
        ),
    ];
    for (field, answer) in descriptions {
        let error = read_description(answer.to_string().as_bytes()).expect_err("it is wrong");
        assert_eq!(error.field.as_deref(), Some(field), "{error}");
    }
}

// Covers: an answer that is as large as it may be, or says only that nothing
// changed, is read. Owner: watch adapter reader.
#[test]
fn an_answer_at_its_limits_is_read() {
    let nodes: Vec<Value> = (0..NODES_MAX)
        .map(|index| {
            let after: Vec<String> = index.checked_sub(1).iter().map(usize::to_string).collect();
            json!({ "id": index.to_string(), "name": "n", "state": "passed", "after": after })
        })
        .collect();
    let read = listing(&flow(json!({ "nodes": nodes }))).expect("a listing");
    assert_eq!(
        read.flows.map(|flows| flows[0].nodes.len()),
        Some(NODES_MAX)
    );

    let read = listing(&json!({ "unchanged": true, "warning": "w" })).expect("a listing");
    assert_eq!((read.unchanged, read.items, read.flows), (true, None, None));
}

// Covers: a stranger can't stop a watch with an overlong title or one with a
// control character in it, nor put a terminal's escape into what rho shows.
// Owner: watch adapter reader.
#[test]
fn text_that_others_wrote_is_cut_and_never_refused() {
    let long = "é".repeat(TEXT_MAX_CHARS + 1);
    let cut_to = |max: usize| format!("{}…", "é".repeat(max - 1));
    let whole = "é".repeat(LINE_MAX_CHARS);
    let cases = [
        ("title", long.as_str(), cut_to(LINE_MAX_CHARS)),
        ("title", whole.as_str(), whole.clone()),
        ("title", "a\nb\u{1b}[31m\u{2028}c", "a b [31m c".to_owned()),
        ("text", long.as_str(), cut_to(TEXT_MAX_CHARS)),
        ("text", "a\r\n\tb\u{1b}[31m", "a\r\n\tb [31m".to_owned()),
    ];
    for (field, given, expected) in cases {
        let read = listing(&item(json!({ field: given }))).expect("a listing");
        let item = read.items.expect("items").remove(0);
        let kept = if field == "title" {
            Some(item.title)
        } else {
            item.text
        };
        assert_eq!(kept, Some(expected), "{field}");
    }

    // Each other place that takes such text.
    let dirty = "a\nb";
    let wait = json!({ "for": "check", "what": dirty, "who": [dirty] });
    let answer = with(
        flow(json!({
            "title": dirty, "note": dirty,
            "versions": [{ "id": "1", "label": dirty, "title": dirty, "author": dirty }],
            "nodes": [{ "id": "n", "name": dirty, "state": "passed", "note": dirty, "wait": wait,
                        "next": { "state": "waiting", "note": dirty } }],
        })),
        json!({
            "warning": dirty,
            "items": [{ "id": "1", "title": dirty, "state": "open", "fields": { "by": dirty } }],
        }),
    );
    let read = serde_json::to_string(&listing(&answer).expect("a listing")).expect("JSON");
    let given = answer.to_string();
    assert_eq!(read.matches(r"a\nb").count(), 0, "{read}");
    assert_eq!(read.matches("a b").count(), given.matches(r"a\nb").count());
}

// Covers: an adapter written for a later rho keeps working with this one.
// Owner: watch adapter reader.
#[test]
fn a_word_from_a_later_rho_is_not_an_error() {
    let description = json!({
        "protocol": 1, "name": "Pipelines", "homepage": "https://example.com",
        "config": [{ "name": "project", "label": "Project", "secret": false }],
        "fields": [
            { "name": "took", "label": "Took", "type": "duration" },
            { "name": "at", "label": "At", "type": "time" },
            { "name": "by", "label": "By" },
        ],
    });
    let field = |key: &str, text: &str, kind| ItemField {
        name: name(key),
        label: label(text),
        kind,
    };
    assert_eq!(
        read_description(description.to_string().as_bytes()),
        Ok(Description {
            protocol: 1,
            name: label("Pipelines"),
            config: vec![ConfigField {
                name: name("project"),
                label: label("Project"),
                example: None,
                optional: false,
            }],
            fields: vec![
                field("took", "Took", OrLater::Later("duration".to_owned())),
                field("at", "At", OrLater::Known(FieldType::Time)),
                field("by", "By", OrLater::Known(FieldType::String)),
            ],
        })
    );

    let wait = |word: &str| {
        let answer = node(json!({ "wait": { "for": word }, "tests": 812 }));
        let nodes = listing(&answer).expect("a listing").flows.expect("flows");
        nodes[0].nodes[0].wait.clone().expect("a wait").reason
    };
    assert_eq!(wait("turn"), OrLater::Known(WaitFor::Turn));
    assert_eq!(wait("budget"), OrLater::Later("budget".to_owned()));
}

// Covers: a source's rate limit and when it ends reach rho; a kind of a later
// rho reads; stray output is told apart from a failure.
// Owner: watch adapter reader.
#[test]
fn a_failure_reads_from_its_envelope() {
    let at = Timestamp::try_from("2026-12-24T01:00:00Z".to_owned()).expect("a time");
    let cases = [
        ("signed_out", None, OrLater::Known(FailureKind::SignedOut)),
        ("not_found", None, OrLater::Known(FailureKind::NotFound)),
        ("failed", None, OrLater::Known(FailureKind::Failed)),
        (
            "rate_limited",
            Some(at),
            OrLater::Known(FailureKind::RateLimited),
        ),
        ("paused", None, OrLater::Later("paused".to_owned())),
    ];
    for (kind, retry_at, expected) in cases {
        let answer = json!({ "error": { "kind": kind, "message": "why", "retry_at": retry_at } });
        assert_eq!(
            read_failure(answer.to_string().as_bytes()),
            Ok(Failure {
                error: AdapterError {
                    kind: expected,
                    message: "why".to_owned(),
                    retry_at,
                }
            })
        );
    }
    assert!(read_failure(b"Traceback (most recent call last):").is_err());
}
