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
    check(&adapter, &url_on_adapter(URL).unwrap(), URL).await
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
describe) echo '{{"protocol":1,"name":"Gitea","verbs":["detail","status"],"actions":["merge"]}}' ;;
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
            (no_branch.as_str(), &right),
            ("branch fix", &right),
        ]
    );
    assert!(report.acts);
}

// Covers: what a daemon would refuse fails the check, in every call it
// touches: `merge` without `detail`, an open pull request without a head
// when the adapter merges or about another pull request, an error the
// adapter gives, and a pull request on a branch that can't have one. A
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
describe) echo '{{"protocol":1,"name":"Gitea","verbs":["detail","status"],"actions":["merge"]}}' ;;
status) echo '{{"error":{{"kind":"signed_out","message":"Set TOKEN."}}}}'; exit 1 ;;
summary) echo '{no_head}' ;;
detail) echo '{no_head}' | sed 's/"number":12/"number":13/' ;;
branch) echo null ;;
esac"#,
        no_head = summary("")
    ))
    .await;
    assert_eq!(wrong(&report), of(&["status", "summary", "detail"]));
    assert_eq!(report.calls[1].findings.wrong, ["Set TOKEN."]);
}
