//! Expand the current head pipeline, including pipelines run in a fork.

use serde::Deserialize;

use super::{CheckRun, CheckStatus, GitLab, MergeRequest, Pipeline, PAGE};

pub(super) async fn checks(api: &GitLab, mr: &MergeRequest) -> (Vec<CheckRun>, u32) {
    let (Some(head), Some((_, aggregate))) = (&mr.head_pipeline, mr.pipeline()) else {
        return (Vec::new(), 0);
    };
    let (Some(project), Some(id)) = (head.project_id, head.id) else {
        return (vec![aggregate], 1);
    };
    // GitLab excludes retried jobs by default. Don't follow pagination on every poll.
    let path = format!("projects/{project}/pipelines/{id}/jobs?per_page={PAGE}");
    let Ok(Some(page)) = api.get_page::<Job>(&path).await else {
        // A failed read isn't evidence of a pass or a new failure.
        return (Vec::new(), 1);
    };
    job_checks(head, aggregate, page.rows, page.next)
}

#[derive(Deserialize)]
struct Job {
    pipeline: Pipeline,
    name: String,
    stage: Option<String>,
    web_url: Option<String>,
    status: String,
    allow_failure: bool,
}

impl Job {
    fn check(self, head: &Pipeline) -> Option<CheckRun> {
        if self.pipeline.id != head.id
            || self.pipeline.project_id != head.project_id
            || self.pipeline.sha != head.sha
            || self.pipeline.status != head.status
        {
            return None;
        }
        // Watches report even non-required failures, so required=false alone
        // wouldn't keep an allowed failure from waking the user.
        let status = match self.status.as_str() {
            "success" => CheckStatus::Passed,
            "failed" | "canceled" if self.allow_failure => CheckStatus::Neutral,
            "failed" | "canceled" if head.status == "success" => return None,
            "failed" => CheckStatus::Failed,
            "canceled" => CheckStatus::Cancelled,
            "skipped" => CheckStatus::Skipped,
            "manual" if self.allow_failure => CheckStatus::Skipped,
            "running" | "canceling" => CheckStatus::Running,
            "created"
            | "waiting_for_resource"
            | "preparing"
            | "pending"
            | "manual"
            | "scheduled" => CheckStatus::Pending,
            _ => return None,
        };
        Some(CheckRun {
            name: self.name,
            workflow: self.stage,
            status,
            url: self.web_url,
            required: self.allow_failure.then_some(false),
        })
    }
}

fn job_checks(
    head: &Pipeline,
    aggregate: CheckRun,
    jobs: Vec<Job>,
    next: Option<u32>,
) -> (Vec<CheckRun>, u32) {
    // A next page means at least one more job. Count unknown
    // rows too: watches won't declare a gate passed while checks are unread.
    let mut total = jobs.len() + usize::from(next.is_some());
    let mut checks: Vec<_> = jobs.into_iter().filter_map(|job| job.check(head)).collect();
    // Trigger jobs are a separate endpoint. A green list of ordinary jobs
    // must not override a pipeline still waiting on (or failed by) a bridge.
    let represented = match aggregate.status {
        CheckStatus::Running | CheckStatus::Pending => checks
            .iter()
            .any(|check| matches!(check.status, CheckStatus::Running | CheckStatus::Pending)),
        CheckStatus::Failed | CheckStatus::Cancelled => checks
            .iter()
            .any(|check| matches!(check.status, CheckStatus::Failed | CheckStatus::Cancelled)),
        CheckStatus::Passed | CheckStatus::Neutral | CheckStatus::Skipped => total != 0,
    };
    if !represented {
        checks.push(aggregate);
        total += 1;
    }
    checks.sort_by_key(|check| check.status);
    (checks, u32::try_from(total.max(1)).unwrap_or(u32::MAX))
}

#[cfg(test)]
#[path = "jobs_tests.rs"]
mod tests;
