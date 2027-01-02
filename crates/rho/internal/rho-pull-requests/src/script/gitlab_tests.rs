//! The GitLab script, through a fake `glab`.
use pretty_assertions::assert_eq;
use rho_protocol::methods::{
    ForgePullRequestAction, LeftOutFile, LeftOutWhy, PullRequestMergeMethod,
};
use serde_json::{json, Value as Json};

use super::{FailedAs, Fixture};
use crate::{
    model::{
        CheckStatus, Found, MergeMethod, Post, PrDetail, PrId, Rollup, ThreadSide, ThreadState,
        Viewer,
    },
    script::call::CallFailed,
};

const PROJECT: &str = "projects/team%2Fproject";
const MR: &str = "projects/team%2Fproject/merge_requests/7";
const OK: &str = "200 OK";

fn head() -> String {
    "a".repeat(40)
}

impl Fixture {
    fn gitlab() -> Self {
        Self::new("gitlab.com").glab("user", OK, &json!({"username": "reviewer"}))
    }

    /// `glab` answers a read of `path`.
    fn glab(self, path: &str, status: &str, body: &Json) -> Self {
        self.glab_with(path, "GET", status, body)
    }

    fn glab_with(self, path: &str, method: &str, status: &str, body: &Json) -> Self {
        let input = if method == "GET" { "" } else { " --input -" };
        let args = format!("api {path} --hostname gitlab.com --method {method} --include{input}");
        // glab mixes its line endings, and prints the body of an error too.
        let text = format!("HTTP/2.0 {status}\nSet-Cookie: secret\r\n\r\n{body}");
        let code = i32::from(!status.starts_with('2'));
        self.prints(&args, code, "", &text)
    }

    fn asked_gitlab(&self) -> String {
        std::fs::read_to_string(self.home.path().join("asked")).unwrap_or_default()
    }

    fn mr(&self) -> PrId {
        PrId {
            repo: self.repo(),
            number: 7,
        }
    }

    async fn act(&self, action: ForgePullRequestAction) -> Result<(), CallFailed> {
        self.forge.act(&self.mr(), action, None).await
    }
}

fn merge_request(changes: &Json) -> Json {
    let mut mr = json!({
        "iid": 7, "title": "Fix", "web_url": "https://gitlab.com/team/project/-/merge_requests/7",
        "state": "opened", "draft": false, "sha": head(),
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z",
        "author": {"username": "author"}, "source_branch": "fix", "target_branch": "main",
        "user_notes_count": 0
    });
    let (Json::Object(mr_fields), Json::Object(changes)) = (&mut mr, changes.clone()) else {
        panic!("expected objects")
    };
    mr_fields.extend(changes);
    mr
}

async fn detail(fixture: Fixture, changes: &Json) -> Result<PrDetail, String> {
    let fixture = fixture.glab(MR, OK, &merge_request(changes));
    fixture.detail(7).await.map_err(|error| error.to_string())
}

// Covers: a failure's headers and body, which can hold secrets, reach no
// error, and each status is what it says.
// Owner: the GitLab script
#[tokio::test]
async fn an_http_error_says_its_status_and_nothing_else() {
    for (status, expected) in [
        ("401 Unauthorized", FailedAs::SignedOut),
        ("404 Not Found", FailedAs::NotFound),
        ("403 Forbidden", FailedAs::Failed),
    ] {
        let fixture = Fixture::gitlab().glab("user", status, &json!({"message": "body"}));
        let error = fixture.account().await.unwrap_err();
        assert_eq!(error.kind, expected);
        assert!(!error.message.contains("secret") && !error.message.contains("body"));
    }
}

// Covers: glab gives a token from the environment for any server, which would
// then get it.
// Owner: the GitLab script
#[tokio::test]
async fn only_a_saved_token_signs_in_to_a_server() {
    for (saved, other, expected) in [("own", "", true), ("", "", false), ("any", "any", false)] {
        let token = |host: &str| format!("config get token --host {host}");
        let fixture = Fixture::of("gitlab", "*")
            .prints(&token("*"), 0, "", saved)
            .prints(&token("none.invalid"), 0, "", other);
        assert_eq!(
            fixture.forge.is_signed_in().await,
            Ok(expected),
            "{saved} {other}"
        );
    }
}

// Covers: a branch shows a fork's merge request or an old one, or the default
// branch shows one at all.
// Owner: the GitLab script
#[tokio::test]
async fn a_branch_prefers_its_own_open_request_over_a_fork_and_a_newer_merged_one() {
    let list = format!("{PROJECT}/merge_requests?scope=all&state=all&source_branch=a%2Fb&order_by=created_at&sort=desc&per_page=100");
    let row = |iid: u32, from: u32, state: &str| json!({"iid": iid, "project_id": 10, "source_project_id": from, "state": state});
    let rows = json!([
        row(9, 20, "opened"),
        row(8, 10, "merged"),
        row(7, 10, "opened"),
        row(6, 10, "opened")
    ]);
    let ask = async |default: &str, rows: &Json| {
        let fixture = Fixture::gitlab()
            .glab(&list, OK, rows)
            .glab(PROJECT, OK, &json!({"default_branch": default}))
            .glab(MR, OK, &merge_request(&json!({})));
        fixture
            .branch("a/b")
            .await
            .map_err(|error| error.to_string())
    };
    let Found::Pr(found) = ask("main", &rows).await.unwrap() else {
        panic!("missing merge request")
    };
    assert_eq!(found.id.number, 7);
    assert_eq!(ask("a/b", &rows).await, Ok(Found::None));
    let forks = json!(vec![row(9, 20, "opened"); 100]);
    assert!(ask("main", &forks).await.unwrap_err().contains("forks"));
    assert_eq!(ask("a/b", &forks).await, Ok(Found::None));
    assert_eq!(
        ask("main", &json!([row(9, 20, "opened")])).await,
        Ok(Found::None)
    );
}

// Covers: a pipeline of an earlier commit, or one that was skipped, passes for
// the newest commit.
// Owner: the GitLab script
#[tokio::test]
async fn only_success_on_the_current_head_passes() {
    for (sha, status, rollup, checks) in [
        ("old".to_owned(), "success", Rollup::Unsaid, vec![]),
        (head(), "skipped", Rollup::Unsaid, vec![]),
        (
            head(),
            "manual",
            Rollup::Pending,
            vec![CheckStatus::Pending],
        ),
        (head(), "failed", Rollup::Failing, vec![CheckStatus::Failed]),
        (
            head(),
            "success",
            Rollup::Passing,
            vec![CheckStatus::Passed],
        ),
    ] {
        let pipeline = json!({"head_pipeline": {"sha": sha, "status": status}});
        let read = detail(Fixture::gitlab(), &pipeline).await.unwrap();
        let statuses: Vec<_> = read.checks.iter().map(|check| check.status).collect();
        assert_eq!(
            (read.summary.change.rollup, statuses),
            (rollup, checks),
            "{status}"
        );
    }
}

// Covers: a job that wasn't read, or that doesn't list, neither completes a
// green gate nor reports an old failure, an allowed failure wakes nobody, and
// green jobs don't pass a pipeline that waits on another one.
// Owner: the GitLab script
#[tokio::test]
async fn jobs_say_what_the_pipeline_says_and_what_was_not_read() {
    use CheckStatus::{Failed, Neutral, Passed, Running};
    let job = |pipeline: &str, status: &str, allow_failure: bool, sha: &str| {
        json!({
            "pipeline": {"id": 9, "project_id": 42, "sha": sha, "status": pipeline},
            "name": "lint", "stage": "test", "status": status, "allow_failure": allow_failure,
            "web_url": "https://gitlab.com/fork/b/-/jobs/1"
        })
    };
    let head = head();
    let green = |pipeline: &str| job(pipeline, "success", false, &head);
    for (pipeline, jobs, more, expected, total) in [
        (
            "failed",
            vec![
                job("failed", "failed", true, &head),
                job("failed", "failed", false, &head),
            ],
            false,
            vec![Failed, Neutral],
            2,
        ),
        ("success", vec![green("success")], true, vec![Passed], 2),
        (
            "success",
            vec![green("success"), job("success", "unknown", false, &head)],
            false,
            vec![Passed],
            2,
        ),
        (
            "success",
            vec![green("success"), job("success", "failed", true, "old")],
            false,
            vec![Passed],
            2,
        ),
        (
            "running",
            vec![green("running")],
            false,
            vec![Running, Passed],
            2,
        ),
        (
            "failed",
            vec![green("failed")],
            false,
            vec![Failed, Passed],
            2,
        ),
        ("success", vec![], false, vec![Passed], 1),
        ("success", vec![], true, vec![Passed], 2),
    ] {
        let path = "projects/42/pipelines/9/jobs?per_page=100";
        let status = if more { "200 OK\nX-Next-Page: 2" } else { OK };
        let fixture = Fixture::gitlab().glab(path, status, &json!(jobs));
        let changes =
            json!({"head_pipeline": {"id": 9, "project_id": 42, "sha": head, "status": pipeline}});
        let read = detail(fixture, &changes).await.unwrap();
        let statuses: Vec<_> = read.checks.iter().map(|check| check.status).collect();
        assert_eq!(
            (statuses, read.checks_total),
            (expected, total),
            "{pipeline} {jobs:?}"
        );
    }
}

// Covers: a merge request isn't shown at all because GitLab refuses something
// it can be shown without, or passes without checks that weren't read.
// Owner: the GitLab script
#[tokio::test]
async fn a_merge_request_shows_without_its_account_settings_and_jobs() {
    let refused = json!({});
    let fixture = Fixture::gitlab()
        .glab("user", "403 Forbidden", &refused)
        .glab(PROJECT, "500 Internal Server Error", &refused)
        .glab(
            "projects/42/pipelines/9/jobs?per_page=100",
            "403 Forbidden",
            &refused,
        );
    let (_, mut changes) = plain();
    changes["head_pipeline"] =
        json!({"id": 9, "project_id": 42, "sha": head(), "status": "success"});
    let read = detail(fixture, &changes).await.unwrap();
    assert_eq!(read.viewer, Viewer::Unavailable);
    assert_eq!(read.merge_methods, []);
    assert_eq!((read.checks.len(), read.checks_total), (1, 2));
}

fn note(id: u64, more: &Json) -> Json {
    let mut note = json!({"id": id, "author": {"username": "a"}, "body": "Comment",
        "created_at": "2026-12-01T00:00:00Z", "system": false});
    note.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    note
}

// Covers: replies on an old diff stay with their thread and count once, and
// an internal note is marked, so that no channel sees it.
// Owner: the GitLab script
#[tokio::test]
async fn threads_keep_their_replies_apart_from_general_comments() {
    let head = head();
    let plain = |id: u64| note(id, &json!({}));
    let root = note(
        1,
        &json!({"resolved": true, "position": {"old_path": "before", "new_path": "after",
        "old_line": 7, "new_line": null, "head_sha": "previous"}}),
    );
    let fixed = note(
        7,
        &json!({"resolved": true, "position": {"new_path": "after", "old_line": 9,
        "new_line": 10, "head_sha": head}}),
    );
    let rows = json!([
        {"id": "diff", "notes": [root, note(6, &json!({"resolved": false}))]},
        {"id": "general", "notes": [plain(2), plain(5)]},
        {"id": "event", "notes": [note(3, &json!({"system": true}))]},
        {"id": "single", "notes": [note(4, &json!({"internal": true}))]},
        {"id": "fixed", "notes": [fixed]}
    ]);
    let path = format!("{MR}/discussions?per_page=100&page=1");
    let fixture = Fixture::gitlab().glab(&path, OK, &rows);
    let read = detail(fixture, &json!({"user_notes_count": 6}))
        .await
        .unwrap();
    assert_eq!(read.viewer, Viewer::Login("reviewer".into()));
    let posts: Vec<_> = read
        .posts
        .iter()
        .map(|post| (post.id.as_str(), post.restricted))
        .collect();
    assert_eq!(posts, [("2", false), ("4", true), ("5", false)]);
    let ids = |posts: &[Post]| posts.iter().map(|post| post.id.clone()).collect::<Vec<_>>();
    let threads: Vec<_> = read
        .threads
        .iter()
        .map(|thread| {
            (
                thread.path.as_str(),
                thread.line,
                thread.side,
                thread.state,
                ids(&thread.comments),
            )
        })
        .collect();
    assert_eq!(
        threads,
        [
            (
                "before",
                Some(7),
                Some(ThreadSide::Old),
                ThreadState::Outdated,
                vec!["1".into(), "6".into()]
            ),
            (
                "after",
                Some(10),
                Some(ThreadSide::New),
                ThreadState::Resolved,
                vec!["7".into()]
            ),
        ]
    );
    assert_eq!(
        read.threads[0].comments[1].url,
        "https://gitlab.com/team/project/-/merge_requests/7#note_6"
    );
}

// Covers: a part of the discussions passes for all of them.
// Owner: the GitLab script
#[tokio::test]
async fn missing_or_repeated_notes_are_an_error() {
    let row = json!({"id": "one", "notes": [note(1, &json!({}))]});
    for rows in [json!([row]), json!([row, row])] {
        let path = format!("{MR}/discussions?per_page=100&page=1");
        let fixture = Fixture::gitlab().glab(&path, OK, &rows);
        let error = detail(fixture, &json!({"user_notes_count": 2}))
            .await
            .unwrap_err();
        assert!(error.contains("notes"), "{error}");
    }
}

/// A project and a merge request that merge with a plain merge commit.
fn plain() -> (Json, Json) {
    (
        json!({"merge_method": "merge", "squash_option": "default_off",
            "remove_source_branch_after_merge": false}),
        json!({"should_remove_source_branch": null, "force_remove_source_branch": false,
            "squash": false, "squash_on_merge": false, "merge_when_pipeline_succeeds": false,
            "detailed_merge_status": "mergeable"}),
    )
}

// Covers: a merge that squashes, rebases or deletes the branch is offered as a
// plain merge.
// Owner: the GitLab script
#[tokio::test]
async fn a_merge_is_offered_only_when_it_keeps_the_branch_and_its_commits() {
    let methods = async |project: &Json, mr: &Json| {
        let fixture = Fixture::gitlab().glab(PROJECT, OK, project);
        detail(fixture, mr).await.unwrap().merge_methods
    };
    let (project, mr) = plain();
    assert_eq!(methods(&project, &mr).await, [MergeMethod::Merge]);
    for (key, value) in [
        ("merge_method", json!("ff")),
        ("merge_method", json!("rebase_merge")),
        ("squash_option", json!("always")),
        ("squash_option", json!("unknown")),
        ("remove_source_branch_after_merge", json!(true)),
    ] {
        let mut changed = project.clone();
        changed[key] = value;
        assert_eq!(methods(&changed, &mr).await, [], "{changed}");
    }
    for key in mr
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| *key != "detailed_merge_status")
    {
        let mut changed = mr.clone();
        changed[key] = json!(true);
        assert_eq!(methods(&project, &changed).await, [], "{key}");
        changed.as_object_mut().unwrap().remove(key);
        assert_eq!(methods(&project, &changed).await, [], "missing {key}");
    }
}

// Covers: what the page offered may have changed since, and GitLab checks
// only the commit as it merges.
// Owner: the GitLab script
#[tokio::test]
async fn a_merge_checks_the_settings_again_and_that_it_happened() {
    let (project, mr) = plain();
    let merge = |method| ForgePullRequestAction::Merge {
        method,
        head_oid: head(),
    };
    let ask = async |squash: bool, merged: &str, method| {
        let mut mr = merge_request(&mr);
        mr["squash"] = squash.into();
        let fixture = Fixture::gitlab()
            .glab(PROJECT, OK, &project)
            .glab(MR, OK, &mr)
            .glab_with(
                &format!("{MR}/merge"),
                "PUT",
                OK,
                &json!({"state": merged, "sha": head()}),
            );
        let done = fixture.act(merge(method)).await.is_ok();
        (done, fixture.asked_gitlab().contains("/merge "))
    };
    assert_eq!(
        ask(false, "merged", PullRequestMergeMethod::Merge).await,
        (true, true)
    );
    assert_eq!(
        ask(false, "opened", PullRequestMergeMethod::Merge).await,
        (false, true)
    );
    assert_eq!(
        ask(true, "merged", PullRequestMergeMethod::Merge).await,
        (false, false)
    );
    assert_eq!(
        ask(false, "merged", PullRequestMergeMethod::Squash).await,
        (false, false)
    );
}

// Covers: a draft change that GitLab refused passes for done.
// Owner: the GitLab script
#[tokio::test]
async fn a_draft_change_needs_gitlab_to_confirm_it() {
    let said = |draft: bool, errors: Json, denied: Json| {
        json!({"errors": denied, "data": {"mergeRequestSetDraft": {
            "errors": errors, "mergeRequest": {"iid": "7", "draft": draft}}}})
    };
    for (answer, expected) in [
        (said(false, json!([]), json!([])), true),
        (said(true, json!([]), json!([])), false),
        (said(false, json!(["denied"]), json!([])), false),
        (
            said(false, json!([]), json!([{"message": "denied"}])),
            false,
        ),
        (json!({"data": null}), false),
    ] {
        let fixture = Fixture::gitlab().glab_with("graphql", "POST", OK, &answer);
        let done = fixture.act(ForgePullRequestAction::Ready).await;
        assert_eq!(done.is_ok(), expected, "{answer}");
    }
}

// Covers: a comment's line runs as a GitLab quick action.
// Owner: the GitLab script
#[tokio::test]
async fn a_comment_cannot_merge_the_request() {
    let path = format!("{MR}/notes");
    for (body, sent) in [("Looks good\r\n/merge", false), ("Try `/merge`.", true)] {
        let fixture = Fixture::gitlab().glab_with(&path, "POST", "201 Created", &json!({"id": 1}));
        let comment = ForgePullRequestAction::Comment { body: body.into() };
        assert_eq!(fixture.act(comment).await.is_ok(), sent, "{body}");
        assert_eq!(!fixture.asked_gitlab().is_empty(), sent, "{body}");
    }
}

// Covers: a file missing from a diff isn't named, or an incomplete file count
// passes for all files.
// Owner: the GitLab script
#[tokio::test]
async fn a_diff_tells_what_gitlab_left_out_from_what_rho_cut() {
    let first = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n";
    let head = head();
    let mut answer = json!({
        "sha": head, "diff_refs": {"head_sha": head}, "overflow": true, "changes_count": "4",
        "changes": [
            {"old_path": "a", "new_path": "a", "diff": "--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n"},
            {"old_path": "b", "new_path": "b", "too_large": true, "diff": ""},
            {"old_path": "c", "new_path": "c", "diff": "diff --git a/c b/c\n--- a/c\n+++ b/c\n@@ -0,0 +1 @@\n+new\n"}
        ]
    });
    let ask = async |answer: &Json| {
        let fixture = Fixture::gitlab().glab(&format!("{MR}/changes?unidiff=true"), OK, answer);
        let limit = u64::try_from(first.len()).unwrap();
        fixture.forge.diff(&fixture.mr(), limit).await
    };
    let changes = ask(&answer).await.unwrap().unwrap();
    assert_eq!((changes.head_oid, changes.files), (head, 4));
    assert_eq!(changes.cut.patch, first.as_bytes());
    assert_eq!(
        changes.cut.left_out,
        [
            LeftOutFile::new("c", 1, 0, LeftOutWhy::Limit),
            LeftOutFile::new("b", 0, 0, LeftOutWhy::NoText),
        ]
    );
    answer["changes_count"] = json!("1000+");
    assert!(ask(&answer).await.is_err());
}
