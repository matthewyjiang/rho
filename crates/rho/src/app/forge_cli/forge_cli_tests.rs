use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use rho_protocol::forge_adapter::REFERENCE_MAX_CHARS;
use rho_pull_requests::test_script::asking;
use rho_tui_pty::write_program;
use serde_json::json;

const URL: &str = "https://git.example.com/team/app/pulls/12";
const HEAD: &str = "8f2c1d7b0e6a4c539d1f7e2a6b8c0d4e5f6a7b8c";

/// What a check of an extension that asks a program in `sh` finds. `body`
/// answers by `$verb` and `$request`.
async fn checked(offers: Value, body: &str) -> Report {
    checked_against(URL, offers, body).await
}

async fn checked_against(reference: &str, offers: Value, body: &str) -> Report {
    let dir = TempDir::new().unwrap();
    write_program(
        &dir.path().join("adapter"),
        &format!("#!/bin/sh\nverb=$1\nrequest=$(cat)\n{body}\n"),
    );
    let home = dir.path().to_str().unwrap();
    let path = format!("{home}:/usr/bin:/bin");
    let login = [("HOME", home), ("PATH", &path)];
    let login = login
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let host = "git.example.com";
    let file = asking(&["adapter"], host, &offers);
    let scripts = HostScript::read(&file.name, &file.source).unwrap();
    let script = HostScript::covering(&scripts, host).unwrap();
    let source = Source::new(script, Arc::new(UserLogin::given(login)));
    check(&source, reference, &[]).await
}

/// What a check of a script that connects git.example.com finds, next to
/// the forges of a new home. `says` is what it
/// declares of its host, and its `resolve` names a pull request for anything.
async fn checked_script(reference: &str, says: &str) -> Report {
    let dir = TempDir::new().unwrap();
    let named = r#"{"repo": {"owner": "team", "name": "app"}, "number": 12}"#;
    let file = dir.path().join("review.star");
    let source = format!(
        r#"extension(
    name = "Review",
    version = "1",
    api = "experimental-1",
    runs = ["sh"],
    git_hosts = {{"git.example.com": {{"name": "Review"{says}}}}},
)

def branch(ask):
    return None

def summary(ask):
    return {named} | {{"title": "Fix", "url": "{URL}", "state": "open"}}

def resolve(ask):
    return {named}
"#
    );
    std::fs::write(&file, source).unwrap();
    let home = dir.path().to_str().unwrap();
    let login = [("HOME", home), ("PATH", "/usr/bin:/bin")];
    let login = login.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let login = Arc::new(UserLogin::given(login.into_iter().collect()));
    let host = "git.example.com";
    let others = other_hosts(host, &dir.path().join(".rho"), &login)
        .await
        .unwrap();
    let script = script(&file, host).unwrap();
    check(&Source::new(script, login), reference, &others).await
}

// Covers: a link on a host another forge serves, built in or an
// extension's, fails the check for that reason, and not because the script
// doesn't claim it. The daemon never asks the script about one, though its
// `link_hosts` name the host.
// Owner: rho forge check
#[tokio::test]
async fn a_link_on_another_forges_host_is_never_the_scripts() {
    for host in ["github.com", "gitlab.com", "gitea.com"] {
        let report = checked_script(
            &format!("https://{host}/reviews/12"),
            &format!(r#", "link_hosts": ["{host}"]"#),
        )
        .await;
        let ran: Vec<(&str, usize)> = report
            .calls
            .iter()
            .map(|call| (call.name.as_str(), call.findings.wrong.len()))
            .collect();
        assert_eq!(ran, [("describe", 1), ("pull request", 1)], "{host}");
        assert!(!report.unresolved, "{host}");
    }
}

// Covers: a `resolve` that rho never asks, because nothing says what it
// reads, is a warning and doesn't fail the check.
// Owner: rho forge check
#[tokio::test]
async fn a_resolve_nothing_leads_to_is_warned_about() {
    for (says, warnings) in [("", 1), (r#", "reference_pattern": "PR-[0-9]+""#, 0)] {
        let report = checked_script(URL, says).await;
        assert_eq!(report.calls[0].findings.ignored.len(), warnings, "{says}");
        assert_eq!(report.wrong(), 0, "{says}: {report}");
    }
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
    let report = checked(
        json!({"name": "Gitea", "verbs": ["detail", "diff", "status"], "actions": ["merge"]}),
        &format!(
            r#"case $verb in
diff) echo '{{"head_oid":"{HEAD}","files":1,"patch":"diff --git a/x b/x\\n"}}' ;;
status) echo '{{"accounts":[{{"login":"ana"}}]}}' ;;
summary) echo '{summary}' ;;
detail) echo '{detail}' ;;
branch) case $request in *'"branch":"fix"'*) echo '{summary}' ;; *) echo null ;; esac ;;
*) exit 9 ;;
esac"#,
            summary = summary(&head),
            detail = summary(&format!(r#"{head},"head":"fix""#)),
        ),
    )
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

    let report = checked(
        json!({"name": "Gitea", "actions": ["merge"]}),
        &format!(
            r#"case $verb in
*) echo '{}' ;;
esac"#,
            summary("")
        ),
    )
    .await;
    assert_eq!(wrong(&report), of(&["describe", &no_branch]));

    let report = checked(
        json!({"name": "Gitea", "verbs": ["detail", "diff", "status"], "actions": ["merge"]}),
        &format!(
            r#"case $verb in
diff) echo '{{"head_oid":"{HEAD}","files":0,"patch":"diff --git a/x b/x\\n"}}' ;;
status) echo '{{"error":{{"kind":"signed_out","message":"Set TOKEN."}}}}'; exit 1 ;;
summary) echo '{no_head}' ;;
detail) echo '{no_head}' | sed 's/"number":12/"number":13/' ;;
branch) echo null ;;
esac"#,
            no_head = summary("")
        ),
    )
    .await;
    assert_eq!(wrong(&report), of(&["status", "summary", "detail", "diff"]));
    assert_eq!(report.calls[1].findings.wrong, ["Set TOKEN."]);
}

// Covers: the check reads a pull request as the daemon does: a reference
// the adapter claims through `resolve` alone, though rho's own forms would
// read its URL as another repository's, and only one it doesn't claim by
// those forms. A `resolve` that names nothing, or a reference that is
// neither or too long to ask about, fails the check.
// Owner: rho forge check
#[tokio::test]
async fn a_claimed_reference_is_checked_as_resolve_reads_it() {
    let bitbucket = "https://git.example.com/projects/team/repos/app/pull-requests/12";
    let named = r#"{"repo":{"owner":"team","name":"app"},"number":12}"#;
    let nothing = r#"{"repo":{"owner":"team","name":"app"},"number":0}"#;
    let no_branch = format!("branch {NO_BRANCH}");
    let right = ["describe", "resolve", "summary", no_branch.as_str()];
    let too_long = format!("PR-{}", "1".repeat(REFERENCE_MAX_CHARS));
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
            too_long.as_str(),
            named,
            &["describe", "pull request"],
            Some("pull request"),
        ),
    ] {
        let report = checked_against(
            reference,
            json!({
                "name": "Review",
                "verbs": ["resolve"],
                "link_hosts": ["git.example.com", "review.example.com", "*.example.com"],
                "reference_pattern": "PR-[0-9]+",
            }),
            &format!(
                r#"case "$verb $request" in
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
        let report = checked(
            json!({"name": "Review", "lookup": "commit"}),
            &format!(
                r#"case $verb in
summary) echo '{found}' ;;
branch) case $request in *'"branch"'*) echo null ;; *) {detached} ;; esac ;;
*) exit 9 ;;
esac"#
            ),
        )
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
