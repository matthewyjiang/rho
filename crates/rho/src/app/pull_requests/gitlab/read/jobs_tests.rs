use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

fn fixture(status: &str) -> MergeRequest {
    serde_json::from_value(json!({
        "title":"Fix", "web_url":"https://gitlab.com/a/b/-/merge_requests/1",
        "state":"opened", "draft":false, "sha":"head", "user_notes_count":0,
        "created_at":"2026-12-01T00:00:00Z", "updated_at":"2026-12-02T00:00:00Z",
        "author":{"username":"a"}, "source_branch":"fix", "target_branch":"main",
        "head_pipeline":{"id":9,"project_id":42,"sha":"head","status":status}
    }))
    .unwrap()
}

fn job(pipeline: &str, status: &str) -> Job {
    serde_json::from_value(json!({
        "pipeline":{"id":9,"project_id":42,"sha":"head","status":pipeline},
        "name":"lint", "stage":"test", "status":status, "allow_failure":false,
        "web_url":"https://gitlab.com/fork/b/-/jobs/1"
    }))
    .unwrap()
}

fn page(status: &str, jobs: Vec<Job>, next: Option<u32>) -> (Vec<CheckRun>, u32) {
    let mr = fixture(status);
    job_checks(
        mr.head_pipeline.as_ref().unwrap(),
        mr.pipeline().unwrap().1,
        jobs,
        next,
    )
}

#[test]
fn allowed_failure_is_advisory_even_when_another_job_fails() {
    let mut advisory = job("failed", "failed");
    advisory.allow_failure = true;
    let mut blocking = job("failed", "failed");
    blocking.name = "build".into();
    let (checks, total) = page("failed", vec![advisory, blocking], None);
    assert_eq!(total, 2);
    assert_eq!(checks.len(), 2);
    assert_eq!(checks[0].status, CheckStatus::Failed);
    assert_eq!(
        checks[1],
        CheckRun {
            name: "lint".into(),
            workflow: Some("test".into()),
            status: CheckStatus::Neutral,
            url: Some("https://gitlab.com/fork/b/-/jobs/1".into()),
            required: Some(false),
        }
    );
}

// Covers: an unread job must neither complete a green gate nor report a stale failure.
// Owner: GitLab jobs to watch checks.
#[test]
fn incomplete_pages_keep_a_check_unread() {
    let mut stale = job("success", "failed");
    stale.pipeline.sha = "old".into();
    stale.allow_failure = true;
    let green = || job("success", "success");
    for (jobs, next) in [
        (vec![green()], Some(2)),
        (vec![green(), job("success", "unknown")], None),
        (vec![green(), stale], None),
    ] {
        let (checks, total) = page("success", jobs, next);
        assert_eq!((checks.len(), total), (1, 2));
        assert_eq!(checks[0].status, CheckStatus::Passed);
    }
}

#[test]
fn green_jobs_do_not_pass_a_pipeline_with_an_unlisted_bridge() {
    for (status, expected) in [
        ("running", CheckStatus::Running),
        ("failed", CheckStatus::Failed),
    ] {
        let (checks, total) = page(status, vec![job(status, "success")], None);
        assert_eq!(total, 2);
        assert_eq!(checks[0].status, expected);
    }
}

// Covers: a parent with only child pipelines needs a passing check to wake its watch.
// Owner: GitLab jobs to watch checks.
#[test]
fn a_successful_child_only_pipeline_passes_when_the_job_list_is_complete() {
    let (checks, total) = page("success", Vec::new(), None);
    assert_eq!(total, 1);
    assert_eq!(checks[0].status, CheckStatus::Passed);
    assert_eq!(page("success", Vec::new(), Some(2)), (Vec::new(), 1));
}
