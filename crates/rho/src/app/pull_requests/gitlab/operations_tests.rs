use pretty_assertions::assert_eq;

use super::*;
use crate::app::pull_requests::model::RepoId;

#[test]
fn a_comment_cannot_merge_the_request() {
    assert!(note("Looks good\r\n/merge").is_err());
    assert_eq!(
        note("Try `/merge`.").unwrap(),
        json!({"body": "Try `/merge`."})
    );
}

#[test]
fn diff_distinguishes_server_omissions_from_the_local_byte_limit() {
    let pr = PrId {
        repo: RepoId {
            host: "gitlab.com".into(),
            owner: "group/team".into(),
            name: "repo".into(),
        },
        number: 7,
    };
    let first = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n";
    let mut response = json!({
        "web_url": "https://gitlab.com/group/team/repo/-/merge_requests/7",
        "sha": "abc", "diff_refs": {"head_sha": "abc"},
        "overflow": true, "changes_count": "4",
        "changes": [
            {"old_path": "a", "new_path": "a", "diff": "--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n"},
            {"old_path": "b", "new_path": "b", "too_large": true, "diff": ""},
            {"old_path": "c", "new_path": "c", "diff": "diff --git a/c b/c\n--- a/c\n+++ b/c\n@@ -0,0 +1 @@\n+new\n"}
        ]
    });
    let patch = |value: &serde_json::Value| {
        serde_json::from_value::<MergeRequest>(value.clone())
            .unwrap()
            .patch(&pr, first.len() as u64)
    };
    let changes = patch(&response).unwrap();
    assert_eq!(changes.head_oid, "abc");
    assert_eq!(changes.files, 4);
    assert_eq!(changes.cut.patch, first.as_bytes());
    assert_eq!(
        changes.cut.left_out,
        vec![
            LeftOutFile::new("b", 0, 0, LeftOutWhy::NoText),
            LeftOutFile::new("c", 1, 0, LeftOutWhy::Limit),
        ]
    );
    response["changes_count"] = json!("1000+");
    assert!(patch(&response).is_err());
}
