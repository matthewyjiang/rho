use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: a draft flag on a closed PR must not make it look active again.
// Owner: GitCafe API translation
#[test]
fn only_open_pulls_can_be_drafts() {
    let repo = RepoId::from_url("git@git.cafe:team/project.git").unwrap();
    for (state, expected) in [
        ("open", PrState::Draft),
        ("closed", PrState::Closed),
        ("merged", PrState::Merged),
    ] {
        let pull: Pull = serde_json::from_value(json!({
            "number": 42, "title": "Fix", "state": state, "draft": true,
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-25T00:00:00Z",
            "sourceBranch": "fix/login", "targetBranch": "main", "changedFiles": null
        }))
        .unwrap();
        let detail = pull.detail(&repo);
        assert_eq!(detail.summary.state, expected);
        assert_eq!(detail.summary.url, "https://git.cafe/team/project/pull/42");
        assert_eq!(detail.summary.change.rollup, Rollup::Unsaid);
        assert_eq!(detail.changed_files, None);
    }
}
