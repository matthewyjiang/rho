use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

fn candidate(number: u32, repo_id: u64) -> TeaPull {
    serde_json::from_value(json!({
        "number": number, "title": "Fix", "state": "open", "merged": false,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        "head": {"ref": "a/b&c", "repo_id": repo_id, "sha": "abc"},
        "base": {"ref": "main", "repo_id": 1}
    }))
    .unwrap()
}

#[tokio::test]
async fn a_fork_and_an_unrelated_head_cannot_hide_the_newest_local_pull() {
    let repo = RepoId::from_url("https://codeberg.org/team/project").unwrap();
    let found = discover(&repo, "a/b&c", async |suffix| {
        let mut other = candidate(/*number*/ 4, /*repo_id*/ 1);
        other.head.name = "another".into();
        match suffix.as_str() {
            "/pulls?state=open&head=a%2Fb%26c&limit=50&page=1" => Ok(vec![
                other,
                candidate(/*number*/ 3, /*repo_id*/ 2),
                candidate(/*number*/ 2, /*repo_id*/ 1),
                candidate(/*number*/ 1, /*repo_id*/ 1),
            ]),
            _ => panic!("unexpected query {suffix}"),
        }
    })
    .await
    .unwrap();
    let Found::Pr(pr) = found else {
        panic!("missing local pull")
    };
    assert_eq!(pr.id.number, 2);
}

#[tokio::test]
async fn an_incomplete_open_search_cannot_fall_back_to_closed_or_missing() {
    let repo = RepoId::from_url("https://gitea.com/team/project").unwrap();
    let result = discover(&repo, "a/b&c", async |suffix| {
        if suffix.contains("state=closed") {
            return Ok(Vec::new());
        }
        Ok((1..=50)
            .map(|n| candidate(/*number*/ n, /*repo_id*/ 2))
            .collect())
    })
    .await;
    assert!(matches!(result, Err(ReadError::Failed(_))));
}

#[test]
fn merged_is_distinct_from_closed_even_when_the_head_repository_is_gone() {
    let pr: TeaPull = serde_json::from_value(json!({
        "number": 1, "title": "Fix", "state": "closed", "merged": true,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z",
        "head": {"ref": "topic", "repo": null}, "base": {"ref": "main"},
        "merge_commit_sha": "def", "user": {"login": "sam"}, "body": "details"
    }))
    .unwrap();
    let pr = pr.into_pull();
    assert!(matches!(pr.state, State::Merged));
    assert_eq!(pr.merge_result_oid.as_deref(), Some("def"));
    assert_eq!(pr.author.unwrap().login, "sam");
    assert_eq!(pr.description.as_deref(), Some("details"));
}
