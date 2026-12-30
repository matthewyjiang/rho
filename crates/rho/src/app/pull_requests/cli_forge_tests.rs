use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

#[test]
fn shorthand_and_links_stay_on_the_saved_login_host() {
    for site in [Site::Gitea, Site::Codeberg] {
        let forge = CliForge(
            site,
            Arc::new(UserLogin::new(
                /*login*/ None,
                crate::caller_context::SESSION_NAMES,
            )),
        );
        let repo = RepoId::from_url(&format!("git@{}:team/app.git", site.host())).unwrap();
        let url = format!("https://{}/other/lib/pulls/7", site.host());
        let linked = forge
            .reference(&format!("{url}/files?tab=1"), None)
            .unwrap();
        assert_eq!(linked.url, url);
        assert_eq!(forge.reference("other/lib#7", Some(&repo)).unwrap(), linked);
    }
}

#[tokio::test(start_paused = true)]
async fn a_stalled_lookup_does_not_lose_its_neighbors_answer() {
    let end = Instant::now() + DEADLINE;
    let (ok, stalled) = tokio::join!(
        lookup(end, std::future::ready(Ok(Found::None))),
        lookup::<Found>(end, std::future::pending()),
    );
    assert_eq!(ok.unwrap(), Found::None);
    assert!(matches!(stalled, Err(ReadError::Failed(_))));
}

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
