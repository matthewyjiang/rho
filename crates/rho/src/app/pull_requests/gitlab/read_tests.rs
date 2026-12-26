use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

#[test]
fn branch_prefers_its_own_open_mr_over_a_fork_and_newer_closed_mr() {
    let rows = serde_json::from_value(json!([
        {"iid": 6, "source_project_id": 20, "state": "opened"},
        {"iid": 5, "source_project_id": 10, "state": "merged"},
        {"iid": 4, "source_project_id": 10, "state": "opened"},
        {"iid": 3, "source_project_id": 10, "state": "opened"}
    ]))
    .unwrap();
    assert_eq!(pick(rows, 10), Ok(4));
}

#[test]
fn only_success_on_the_current_head_can_pass_the_watch_gate() {
    for (sha, status, expected) in [
        ("old", "success", None),
        ("head", "skipped", None),
        (
            "head",
            "manual",
            Some((Rollup::Pending, CheckStatus::Pending)),
        ),
        (
            "head",
            "failed",
            Some((Rollup::Failing, CheckStatus::Failed)),
        ),
        (
            "head",
            "success",
            Some((Rollup::Passing, CheckStatus::Passed)),
        ),
    ] {
        let mr: MergeRequest = serde_json::from_value(json!({
            "title": "Fix", "web_url": "https://gitlab.com/a/b/-/merge_requests/1",
            "state": "opened", "draft": false, "sha": "head",
            "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z",
            "author": {"username": "a"}, "source_branch": "fix", "target_branch": "main",
            "user_notes_count": 0, "head_pipeline": {"sha": sha, "status": status}
        }))
        .unwrap();
        assert_eq!(
            mr.pipeline().map(|(rollup, check)| (rollup, check.status)),
            expected,
            "{sha} {status}"
        );
    }
}
