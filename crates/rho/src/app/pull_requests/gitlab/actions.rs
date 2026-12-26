use rho_protocol::methods::PullRequestMergeMethod;
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};

use super::super::model::{MergeMethod, PrId, RepoId};
use super::{project, GitLab, ReadError};

// Let GitLab apply its own draft prefix. A title read/modify/write could undo
// an edit made by another reviewer.
pub(super) async fn set_draft(api: &GitLab, pr: &PrId, draft: bool) -> Result<(), ReadError> {
    let iid = pr.number.to_string();
    let body = json!({
        "query": "mutation SetDraft($input: MergeRequestSetDraftInput!) { mergeRequestSetDraft(input: $input) { errors mergeRequest { iid draft } } }",
        "variables": {"input": {
            "projectPath": format!("{}/{}", pr.repo.owner, pr.repo.name),
            "iid": iid,
            "draft": draft
        }}
    });
    let response = api.post::<Value>("graphql", body).await?;
    confirm_draft(&response, &iid, draft)
}

fn confirm_draft(response: &Value, iid: &str, draft: bool) -> Result<(), ReadError> {
    let payload = &response["data"]["mergeRequestSetDraft"];
    let mr = &payload["mergeRequest"];
    if response
        .get("errors")
        .is_none_or(|errors| errors == &json!([]))
        && payload["errors"] == json!([])
        && mr["iid"] == iid
        && mr["draft"] == draft
    {
        Ok(())
    } else {
        Err(ReadError::Failed(
            "GitLab did not confirm the draft change. Refresh the merge request.".into(),
        ))
    }
}

#[derive(Deserialize)]
struct Project {
    merge_method: String,
    squash_option: String,
    remove_source_branch_after_merge: bool,
}

// GitLab returns null for unset deletion flags. A missing field, however,
// means the server did not report its policy.
fn deletion_flag<'de, D: Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    Ok(Some(Option::<bool>::deserialize(input)?.unwrap_or(false)))
}

#[derive(Deserialize)]
pub(super) struct MergePolicy {
    #[serde(default, deserialize_with = "deletion_flag")]
    should_remove_source_branch: Option<bool>,
    #[serde(default, deserialize_with = "deletion_flag")]
    force_remove_source_branch: Option<bool>,
    squash: Option<bool>,
    squash_on_merge: Option<bool>,
    merge_when_pipeline_succeeds: Option<bool>,
}

impl MergePolicy {
    async fn check(&self, api: &GitLab, repo: &RepoId) -> Result<(), ReadError> {
        let project = api.get::<Project>(&project(repo)?).await?;
        if project.is_some_and(|project| self.allows_merge(&project)) {
            Ok(())
        } else {
            Err(ReadError::Failed("Cannot confirm a plain merge commit without squash, auto-merge or source branch deletion. Check the settings on GitLab.".into()))
        }
    }

    fn allows_merge(&self, project: &Project) -> bool {
        // PUT /merge can persist squash=true even on failure, and false
        // doesn't clear an existing preference. Never change that preference.
        project.merge_method == "merge"
            && !project.remove_source_branch_after_merge
            && matches!(
                project.squash_option.as_str(),
                "never" | "default_off" | "default_on"
            )
            && self.squash == Some(false)
            && self.squash_on_merge == Some(false)
            && self.should_remove_source_branch == Some(false)
            && self.force_remove_source_branch == Some(false)
            && self.merge_when_pipeline_succeeds == Some(false)
    }

    pub(super) async fn methods(&self, api: &GitLab, repo: &RepoId) -> Vec<MergeMethod> {
        if self.check(api, repo).await.is_ok() {
            vec![MergeMethod::Merge]
        } else {
            Vec::new()
        }
    }
}

#[derive(Deserialize)]
struct Candidate {
    state: String,
    draft: bool,
    sha: String,
    detailed_merge_status: String,
    #[serde(flatten)]
    policy: MergePolicy,
}

#[derive(Deserialize)]
struct MergeResult {
    state: String,
    sha: String,
}

pub(super) async fn merge(
    api: &GitLab,
    pr: &PrId,
    path: &str,
    method: PullRequestMergeMethod,
    head: &str,
) -> Result<(), ReadError> {
    if !matches!(method, PullRequestMergeMethod::Merge) {
        return Err(ReadError::Failed(
            "Only plain merge commits are supported on GitLab.".into(),
        ));
    }
    // Never trust capabilities cached by the client. GitLab checks sha again
    // at the write, but has no equivalent precondition on project settings.
    let mr = api
        .get::<Candidate>(path)
        .await?
        .ok_or_else(|| ReadError::Failed("GitLab merge request not found.".into()))?;
    if mr.state != "opened" || mr.draft || mr.detailed_merge_status != "mergeable" || mr.sha != head
    {
        return Err(ReadError::Failed(
            "Merge request changed or is not mergeable. Refresh and try again.".into(),
        ));
    }
    mr.policy.check(api, &pr.repo).await?;
    let result = api
        .put::<MergeResult>(
            &format!("{path}/merge"),
            json!({"sha": head, "should_remove_source_branch": false, "squash": false}),
        )
        .await?;
    if result.state != "merged" || result.sha != head {
        return Err(ReadError::Failed(
            "GitLab did not confirm the merge. Check the merge request before retrying.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "actions_tests.rs"]
mod tests;
