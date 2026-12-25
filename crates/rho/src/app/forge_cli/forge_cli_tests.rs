use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::executable::write_program;

const URL: &str = "https://git.example.com/team/app/pulls/12";
const HEAD: &str = "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";

/// What a check of an adapter written in `sh` finds. `body` answers by
/// `$verb` and `$request`.
async fn checked(body: &str) -> Report {
    checked_against(URL, body).await
}

async fn checked_against(reference: &str, body: &str) -> Report {
    let dir = TempDir::new().unwrap();
    let program = dir.path().join("adapter");
    write_program(
        &program,
        &format!("#!/bin/sh\nverb=$1\nrequest=$(cat)\n{body}\n"),
    );
    let home = dir.path().to_str().unwrap();
    let login = [("HOME", home), ("PATH", "/usr/bin:/bin")];
    let login = login
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let config = AdapterConfig::new(vec!["~/adapter".to_owned()], BTreeMap::new()).unwrap();
    let login = Arc::new(UserLogin::given(login));
    let adapter = Adapter::new("git.example.com".to_owned(), config, login);
    check(&adapter, reference, &["ghe.example.com".to_owned()]).await
}

/// A summary's fields, with `more`.
fn summary(more: &str) -> String {
    format!(
        r#"{{"repo":{{"owner":"team","name":"app"}},"number":12,"title":"Fix","url":"{URL}","state":"open"{more}}}"#
    )
}

// Covers: a right adapter passes: each verb it lists is asked, `act` never,
// and a branch with no pull request too.
// Owner: rho forge check
#[tokio::test]
async fn a_right_adapter_passes_and_is_never_told_to_act() {
    let head = format!(r#","head_oid":"{HEAD}""#);
    let report = checked(&format!(
        r#"case $verb in
describe) echo '{{"protocol":1,"name":"Gitea","verbs":["detail","diff","status"],"actions":["merge"]}}' ;;
diff) echo '{{"head_oid":"{HEAD}","files":1,"patch":"diff --git a/x b/x\\n"}}' ;;
status) echo '{{"accounts":[{{"login":"ana"}}]}}' ;;
summary) echo '{summary}' ;;
detail) echo '{detail}' ;;
branch) case $request in *'"branch":"fix"'*) echo '{summary}' ;; *) echo null ;; esac ;;
*) exit 9 ;;
esac"#,
        summary = summary(&head),
        detail = summary(&format!(r#"{head},"head":"fix""#)),
    ))
    .await;

    let calls: Vec<(&str, &Findings)> = report
        .calls
        .iter()
        .map(|call| (call.name.as_str(), &call.findings))
        .collect();
    let right = Findings::default();
    let no_branch = format!("branch {NO_BRANCH}");
    assert_eq!(
        calls,
        [
            ("describe", &right),
            ("status", &right),
            ("summary", &right),
            ("detail", &right),
            ("diff", &right),
            (no_branch.as_str(), &right),
            ("branch fix", &right),
        ]
    );
    assert!(report.acts);
}

// Covers: what a daemon would refuse fails the check, in every call it
// touches: `merge` without `detail`, an open pull request without a head
// when the adapter merges or about another pull request, a diff with more
// files than it counts, an error the adapter gives, and a pull request on a branch that can't have one. A
// daemon would offer no merge then, so the head may be missing.
// Owner: rho forge check
#[tokio::test]
async fn what_the_daemon_refuses_fails_the_check() {
    let wrong = |report: &Report| -> Vec<(String, usize)> {
        let calls = report.calls.iter();
        let wrong = calls.filter(|call| !call.findings.wrong.is_empty());
        wrong
            .map(|call| (call.name.clone(), call.findings.wrong.len()))
            .collect()
    };
    let no_branch = format!("branch {NO_BRANCH}");
    let of = |calls: &[&str]| -> Vec<(String, usize)> {
        calls.iter().map(|call| ((*call).to_owned(), 1)).collect()
    };

    let report = checked(&format!(
        r#"case $verb in
describe) echo '{{"protocol":1,"name":"Gitea","actions":["merge"]}}' ;;
*) echo '{}' ;;
esac"#,
        summary("")
    ))
    .await;
    assert_eq!(wrong(&report), of(&["describe", &no_branch]));

    let report = checked(&format!(
        r#"case $verb in
describe) echo '{{"protocol":1,"name":"Gitea","verbs":["detail","diff","status"],"actions":["merge"]}}' ;;
diff) echo '{{"head_oid":"{HEAD}","files":0,"patch":"diff --git a/x b/x\\n"}}' ;;
status) echo '{{"error":{{"kind":"signed_out","message":"Set TOKEN."}}}}'; exit 1 ;;
summary) echo '{no_head}' ;;
detail) echo '{no_head}' | sed 's/"number":12/"number":13/' ;;
branch) echo null ;;
esac"#,
        no_head = summary("")
    ))
    .await;
    assert_eq!(wrong(&report), of(&["status", "summary", "detail", "diff"]));
    assert_eq!(report.calls[1].findings.wrong, ["Set TOKEN."]);
}

// Covers: the check reads a pull request as the daemon does: a reference
// the adapter claims through `resolve` alone, though rho's own forms would
// read its URL as another repository's, and only one it doesn't claim by
// those forms. A `resolve` that names nothing, or a reference that is
// neither or on a host another forge serves, fails the check.
// Owner: rho forge check
#[tokio::test]
async fn a_claimed_reference_is_checked_as_resolve_reads_it() {
    let bitbucket = "https://git.example.com/projects/team/repos/app/pull-requests/12";
    let named = r#"{"repo":{"owner":"team","name":"app"},"number":12}"#;
    let nothing = r#"{"repo":{"owner":"team","name":"app"},"number":0}"#;
    let no_branch = format!("branch {NO_BRANCH}");
    let right = ["describe", "resolve", "summary", no_branch.as_str()];
    for (reference, resolved, calls, wrong) in [
        (bitbucket, named, &right[..], None),
        ("https://review.example.com/#/PR-12", named, &right, None),
        ("PR-12", named, &right, None),
        ("PR-12", "null", &right[..2], Some("resolve")),
        ("PR-12", nothing, &right[..2], Some("resolve")),
        (
            "https://other.example.org/team/app/pulls/12",
            named,
            &["describe", "pull request"],
            Some("pull request"),
        ),
        (
            "https://ghe.example.com/reviews/12",
            named,
            &["describe", "pull request"],
            Some("pull request"),
        ),
    ] {
        let report = checked_against(
            reference,
            &format!(
                r#"case "$verb $request" in
describe*) echo '{{"protocol":1,"name":"Review","verbs":["resolve"],"link_hosts":["git.example.com","review.example.com","*.example.com"],"reference_pattern":"PR-[0-9]+"}}' ;;
resolve*) echo '{resolved}' ;;
summary*'"owner":"team"'*) echo '{summary}' ;;
branch*) echo null ;;
*) exit 9 ;;
esac"#,
                summary = summary("")
            ),
        )
        .await;
        let ran: Vec<&str> = report.calls.iter().map(|call| call.name.as_str()).collect();
        assert_eq!(ran, calls, "{reference} {resolved}");
        let failed: Vec<&str> = report
            .calls
            .iter()
            .filter(|call| !call.findings.wrong.is_empty())
            .map(|call| call.name.as_str())
            .collect();
        assert_eq!(failed, Vec::from_iter(wrong), "{reference} {resolved}");
    }
}

// Covers: an adapter whose `lookup` is `commit` is asked `branch` with no
// branch, about a commit no repository has, which must find none, and
// about the head of the pull request given, which should find it; one that
// finds a pull request for any commit fails the check.
// Owner: rho forge check
#[tokio::test]
async fn a_lookup_by_commit_is_checked_when_described() {
    let no_commit = format!("branch at commit {}", &NO_COMMIT[..12]);
    let head = format!("branch at commit {}", &HEAD[..12]);
    let found = summary(&format!(r#","head_oid":"{HEAD}""#));
    for (detached, wrong) in [
        (
            format!(
                r#"case $request in *'"head_oid":"{HEAD}"'*) echo '{found}' ;; *) echo null ;; esac"#
            ),
            Vec::new(),
        ),
        (format!("echo '{found}'"), vec![no_commit.as_str()]),
    ] {
        let report = checked(&format!(
            r#"case $verb in
describe) echo '{{"protocol":1,"name":"Review","lookup":"commit"}}' ;;
summary) echo '{found}' ;;
branch) case $request in *'"branch"'*) echo null ;; *) {detached} ;; esac ;;
*) exit 9 ;;
esac"#
        ))
        .await;

        let ran: Vec<&str> = report.calls.iter().map(|call| call.name.as_str()).collect();
        let no_branch = format!("branch {NO_BRANCH}");
        assert_eq!(
            ran,
            ["describe", "summary", &no_branch, &no_commit, &head],
            "{detached}"
        );
        assert!(
            report.calls[0]
                .said
                .contains("actions: none, lookup: commit,"),
            "{}",
            report.calls[0].said
        );
        let failed: Vec<&str> = report
            .calls
            .iter()
            .filter(|call| !call.findings.wrong.is_empty())
            .map(|call| call.name.as_str())
            .collect();
        assert_eq!(failed, wrong, "{detached}");
    }
}
