use pretty_assertions::assert_eq;

use super::*;

// Covers: a PR offers the merge methods its repository allows, the
// viewer's default first, else in GitHub's order, so a merge menu never
// offers one the repository forbids.
// Owner: pure unit (parser)
#[test]
fn merges_offer_what_the_repository_allows() {
    use MergeMethod::{Merge, Rebase, Squash};
    let settings = |allowed: [bool; 3], default: Option<&str>| GhMergeSettings {
        merge_commit_allowed: allowed[0],
        squash_merge_allowed: allowed[1],
        rebase_merge_allowed: allowed[2],
        viewer_default_merge_method: default.map(str::to_owned),
    };
    let cases = [
        ([true; 3], Some("REBASE"), vec![Rebase, Merge, Squash]),
        ([true; 3], None, vec![Merge, Squash, Rebase]),
        ([false, true, false], Some("MERGE"), vec![Squash]),
    ];
    for (allowed, default, expected) in cases {
        assert_eq!(
            settings(allowed, default).methods(),
            expected,
            "{allowed:?} {default:?}"
        );
    }
}

// Covers: comments and reviews cut short at their newest: posts older than
// the later cut go, as the other list's posts from then weren't read, and
// count as older.
// Owner: pure unit (parser)
#[test]
fn a_cut_timeline_has_no_holes() {
    let comment = |at: &str| GhComment {
        id: String::new(),
        author: None,
        author_association: None,
        body: "c".to_owned(),
        created_at: at.to_owned(),
        published_at: None,
        state: None,
        url: String::new(),
    };
    let review = |at: &str| GhReview {
        id: String::new(),
        author: None,
        author_association: None,
        body: String::new(),
        state: "APPROVED".to_owned(),
        submitted_at: Some(at.to_owned()),
        url: String::new(),
    };
    let comments = Connection {
        total_count: 10,
        nodes: vec![
            Some(comment("2026-01-02T00:00:00Z")),
            Some(comment("2026-01-04T00:00:00Z")),
        ],
    };
    let reviews = Connection {
        total_count: 2,
        nodes: vec![
            Some(review("2026-01-01T00:00:00Z")),
            Some(review("2026-01-03T00:00:00Z")),
        ],
    };
    let (posts, older) = timeline(comments, reviews);
    let verdicts: Vec<Option<Verdict>> = posts.iter().map(|post| post.verdict).collect();
    assert_eq!(
        verdicts,
        [None, Some(Verdict::Approved), None],
        "the cut is the oldest comment read"
    );
    assert_eq!(older, 8 + 1);
}
