use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;
use crate::forge_adapter::{
    ActionKind, AdapterError, FailureKind, LinkHost, Lookup, MergeMethod, Mergeable, OptionalVerb,
    OrLater, PullRequestState, Repo,
};

fn smallest_summary() -> Value {
    json!({
        "repo": { "owner": "group/subgroup", "name": "app" },
        "number": 12,
        "title": "Fix login",
        "url": "https://git.example.com/group/subgroup/app/pulls/12",
        "state": "open",
    })
}

/// `answer` with `fields` added or replaced.
fn with(mut answer: Value, fields: Value) -> Value {
    let Value::Object(fields) = fields else {
        panic!("fields are an object");
    };
    answer
        .as_object_mut()
        .expect("an answer is an object")
        .extend(fields);
    answer
}

fn text(answer: &Value) -> Vec<u8> {
    answer.to_string().into_bytes()
}

// Covers: an adapter that gives only the required fields, or `null` for the
// rest as a jq or Go adapter does, is understood the same way.
// Owner: forge adapter reader.
#[test]
fn absent_and_null_fields_take_their_defaults() {
    let summary = Summary {
        repo: Repo::new("group/subgroup", "app"),
        number: 12,
        title: "Fix login".to_owned(),
        url: "https://git.example.com/group/subgroup/app/pulls/12"
            .to_owned()
            .try_into()
            .expect("a URL"),
        state: PullRequestState::Open,
        rollup: None,
        head_oid: None,
        updated_at: None,
        opened_at: None,
        merged_at: None,
        mergeable: None,
        review: None,
        repos: Vec::new(),
    };
    let detail = Detail {
        summary: summary.clone(),
        author: None,
        head: None,
        base: None,
        body: String::new(),
        additions: None,
        deletions: None,
        changed_files: None,
        review: None,
        mergeable: Mergeable::Undetermined,
        merge_methods: Vec::new(),
        checks: Vec::new(),
        checks_total: None,
        posts: Vec::new(),
        older_posts: 0,
        threads: Vec::new(),
        older_threads: 0,
        viewer: None,
        merged_by: None,
        merge_commit: None,
        custom_actions: Vec::new(),
        scheduled: Vec::new(),
    };
    let absent = smallest_summary();
    let null = with(
        smallest_summary(),
        json!({
            "rollup": null, "head_oid": null, "updated_at": null, "opened_at": null,
            "merged_at": null, "author": null, "head": null, "base": null, "body": null,
            "additions": null, "deletions": null, "changed_files": null, "review": null,
            "mergeable": null, "merge_methods": null, "checks": null, "checks_total": null,
            "posts": null, "older_posts": null, "threads": null, "older_threads": null,
            "viewer": null, "merged_by": null, "merge_commit": null,
            "custom_actions": null, "scheduled": null, "repos": null,
        }),
    );
    for answer in [absent, null] {
        assert_eq!(read_summary(&text(&answer)), Ok(summary.clone()));
        assert_eq!(read_detail(&text(&answer)), Ok(detail.clone()));
    }

    // `undetermined` is said, unlike an absent one, and is written once.
    let said = with(smallest_summary(), json!({ "mergeable": "undetermined" }));
    let read = read_detail(&text(&said)).expect("a detail");
    let written = serde_json::to_string(&read).expect("JSON");
    assert_eq!(
        (read.summary.mergeable, read_detail(written.as_bytes())),
        (Some(Mergeable::Undetermined), Ok(read))
    );

    let status = read_status(br#"{"accounts": [{"login": "a"}, {"login": "b", "active": null}]}"#)
        .expect("a status");
    assert!(status.accounts.iter().all(|account| account.active));
}

// Covers: the person who writes an adapter is told which field is wrong,
// also in a detail, whose summary fields serde flattens.
// Owner: forge adapter reader.
#[test]
fn a_wrong_value_names_its_field() {
    fn field<T: std::fmt::Debug>(read: Result<T, AnswerError>) -> Option<String> {
        read.expect_err("the answer is wrong").field
    }
    let wrong = |fields| text(&with(smallest_summary(), fields));
    let post = |at: &str| json!({ "posts": [{ "id": "1", "at": at }] });
    let cases = [
        (
            "state",
            field(read_summary(&wrong(json!({ "state": "opened" })))),
        ),
        (
            "state",
            field(read_branch(&wrong(json!({ "state": "opened" })))),
        ),
        (
            "state",
            field(read_detail(&wrong(json!({ "state": "opened" })))),
        ),
        (
            "repo.name",
            field(read_detail(&wrong(
                json!({ "repo": { "owner": "o", "name": 12 } }),
            ))),
        ),
        (
            "url",
            field(read_summary(&wrong(
                json!({ "url": "javascript:alert(1)" }),
            ))),
        ),
        (
            "checks[0].status",
            field(read_detail(&wrong(
                json!({ "checks": [{ "name": "ci", "status": "success" }] }),
            ))),
        ),
        ("posts[0].at", field(read_detail(&wrong(post("yesterday"))))),
        (
            "protocol",
            field(read_description(br#"{"actions": {}, "protocol": 2}"#)),
        ),
        (
            "url",
            field(read_summary(&wrong(
                json!({ "url": "https://a.example/x\ny" }),
            ))),
        ),
        (
            "custom_actions[0].id",
            field(read_description(
                br#"{"protocol": 1, "name": "F",
                     "custom_actions": [{"id": "Merge now", "label": "Merge now"}]}"#,
            )),
        ),
        (
            "groups[0].id",
            field(read_description(
                br#"{"protocol": 1, "name": "F", "groups": [{"id": "", "label": "Merge"}]}"#,
            )),
        ),
        (
            "custom_actions[0].states[0]",
            field(read_description(
                br#"{"protocol": 1, "name": "F",
                     "custom_actions": [{"id": "a", "label": "A", "states": ["opened"]}]}"#,
            )),
        ),
        (
            "custom_actions[0].label",
            field(read_description(
                br#"{"protocol": 1, "name": "F",
                     "custom_actions": [{"id": "a", "label": "Merge\nnow"}]}"#,
            )),
        ),
        (
            "groups[0].label",
            field(read_description(
                br#"{"protocol": 1, "name": "F", "groups": [{"id": "merge", "label": ""}]}"#,
            )),
        ),
        (
            "custom_actions[0].reason",
            field(read_detail(&wrong(json!({ "custom_actions": [
                { "id": "a", "available": false, "reason": "x".repeat(501) },
            ] })))),
        ),
        (
            "scheduled[0].cancel",
            field(read_detail(&wrong(
                json!({ "scheduled": [{ "label": "Merges", "cancel": "x".repeat(65) }] }),
            ))),
        ),
        // As Bitbucket Cloud gives it.
        (
            "head_oid",
            field(read_summary(&wrong(json!({ "head_oid": "2204966717dd" })))),
        ),
        (
            "repos[1].head_oid",
            field(read_detail(&wrong(json!({ "repos": [
                { "repo": { "owner": "team", "name": "app" } },
                { "repo": { "owner": "team", "name": "web" }, "head_oid": "2204966717dd" },
            ] })))),
        ),
    ];
    for (index, (expected, found)) in cases.into_iter().enumerate() {
        assert_eq!(found.as_deref(), Some(expected), "case {index}");
    }
    assert_eq!(field(read_summary(b"{} logged in")), None);
}

// Covers: a script that prints an error but exits 0 does not pass for a
// merge, and the person still reads why. Owner: forge adapter reader.
#[test]
fn an_act_that_prints_an_error_failed() {
    assert_eq!(
        read_acted(br#"{"error": {"kind": "failed", "message": "needs an approval"}}"#),
        Err(AnswerError {
            field: Some("error".to_owned()),
            message: "needs an approval".to_owned(),
        })
    );
    assert_eq!(read_acted(br#"{"error": null}"#), Ok(Acted {}));
}

// Covers: an adapter that also offers what a later rho asks for keeps
// working with this one. Owner: forge adapter reader.
#[test]
fn an_offer_from_a_later_rho_is_not_an_error() {
    assert_eq!(
        read_description(
            br#"{"protocol": 1, "name": "Gitea", "verbs": ["detail", "reviews"],
                 "actions": ["merge", "close"], "homepage": "https://gitea.com"}"#
        ),
        Ok(Description {
            protocol: 1,
            name: "Gitea".to_owned(),
            verbs: vec![
                OrLater::Known(OptionalVerb::Detail),
                OrLater::Later("reviews".to_owned()),
            ],
            actions: vec![
                OrLater::Known(ActionKind::Merge),
                OrLater::Later("close".to_owned()),
            ],
            custom_actions: Vec::new(),
            groups: Vec::new(),
            link_hosts: Vec::new(),
            reference_pattern: None,
            lookup: Lookup::Branch,
        })
    );
    let methods = json!({ "merge_methods": ["squash", "fast_forward"] });
    assert_eq!(
        read_detail(&text(&with(smallest_summary(), methods)))
            .expect("a detail")
            .merge_methods,
        vec![
            OrLater::Known(MergeMethod::Squash),
            OrLater::Later("fast_forward".to_owned()),
        ]
    );
}

// Covers: a failure's kind and message reach the person, also with a kind
// of a later rho; output that is not a failure is told apart from one, so
// rho can report stderr instead. Owner: forge adapter reader.
#[test]
fn a_failure_reads_from_its_envelope() {
    let cases = [
        ("signed_out", OrLater::Known(FailureKind::SignedOut)),
        ("not_found", OrLater::Known(FailureKind::NotFound)),
        ("failed", OrLater::Known(FailureKind::Failed)),
        ("rate_limited", OrLater::Later("rate_limited".to_owned())),
    ];
    for (kind, expected) in cases {
        let answer = json!({ "error": { "kind": kind, "message": "why" } });
        assert_eq!(
            read_failure(&text(&answer)),
            Ok(Failure {
                error: AdapterError {
                    kind: expected,
                    message: "why".to_owned(),
                }
            })
        );
    }
    assert!(read_failure(b"Traceback (most recent call last):").is_err());
}

// Covers: a link host names itself, or with `*.` each of its subdomains and
// not itself, so an adapter never claims a look-alike host's links; a host
// with a scheme, port, path or capitals is refused.
// Owner: forge adapter reader.
#[test]
fn a_link_host_matches_itself_or_its_subdomains() {
    let cases = [
        ("review.example.com", "review.example.com", true),
        ("review.example.com", "code.review.example.com", false),
        ("*.review.example.com", "code.review.example.com", true),
        ("*.review.example.com", "a.b.review.example.com", true),
        ("*.review.example.com", "review.example.com", false),
        ("*.review.example.com", "evilreview.example.com", false),
        ("*.review.example.com", ".review.example.com", false),
    ];
    for (pattern, host, matches) in cases {
        let link = LinkHost::try_from(pattern.to_owned()).expect("a link host");
        assert_eq!(link.matches(host), matches, "{pattern} {host}");
    }
    for wrong in [
        "https://review.example.com",
        "review.example.com:443",
        "review.example.com/reviews",
        "Review.example.com",
        "*.",
        "a.*.example.com",
        "",
    ] {
        assert!(LinkHost::try_from(wrong.to_owned()).is_err(), "{wrong}");
    }
}
