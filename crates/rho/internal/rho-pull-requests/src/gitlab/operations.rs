use rho_protocol::methods::{ForgePullRequestAction, LeftOutFile, LeftOutWhy};
use serde::Deserialize;
use serde_json::json;

use super::super::{
    model::PrId,
    patch::{quoted, Changes, Cutter, FILE_START},
};
use super::{project, GitLab, ReadError};

fn merge_request(pr: &PrId) -> Result<String, ReadError> {
    Ok(format!(
        "{}/merge_requests/{}",
        project(&pr.repo)?,
        pr.number
    ))
}

pub(super) async fn act(
    api: &GitLab,
    pr: &PrId,
    action: ForgePullRequestAction,
) -> Result<(), ReadError> {
    use super::actions;
    use ForgePullRequestAction as Action;

    let path = merge_request(pr)?;
    match action {
        Action::Comment { body } => api
            .post::<serde::de::IgnoredAny>(&format!("{path}/notes"), note(&body)?)
            .await
            .map(|_| ()),
        Action::Ready | Action::Draft => {
            let draft = matches!(action, Action::Draft);
            actions::set_draft(api, pr, draft).await
        }
        Action::Merge {
            method, head_oid, ..
        } => actions::merge(api, pr, &path, method, &head_oid).await,
        _ => Err(ReadError::Failed("Unsupported GitLab action.".into())),
    }
}

fn note(body: &str) -> Result<serde_json::Value, ReadError> {
    // GitLab can execute quick actions (including /merge) in a note.
    if body
        .split(['\r', '\n'])
        .any(|line| line.trim_start().starts_with('/'))
    {
        return Err(ReadError::Failed(
            "quote lines starting with / to avoid GitLab quick actions".into(),
        ));
    }
    Ok(json!({"body": body}))
}

pub(super) async fn diff(api: &GitLab, pr: &PrId, limit: u64) -> Result<Changes, ReadError> {
    let path = format!("{}/changes?unidiff=true", merge_request(pr)?);
    api.get::<MergeRequest>(&path)
        .await?
        .ok_or_else(|| ReadError::Failed("GitLab merge request not found".into()))?
        .patch(pr, limit)
}

#[derive(Deserialize)]
struct MergeRequest {
    web_url: String,
    sha: String,
    diff_refs: Option<DiffRefs>,
    overflow: bool,
    changes_count: Option<String>,
    changes: Vec<Change>,
}

#[derive(Deserialize)]
struct DiffRefs {
    head_sha: String,
}

#[derive(Deserialize)]
struct Change {
    old_path: String,
    new_path: String,
    diff: Option<String>,
    #[serde(default)]
    collapsed: bool,
    #[serde(default)]
    too_large: bool,
}

impl MergeRequest {
    fn patch(self, pr: &PrId, limit: u64) -> Result<Changes, ReadError> {
        let expected = format!(
            "https://gitlab.com/{}/{}/-/merge_requests/{}",
            pr.repo.owner, pr.repo.name, pr.number
        );
        if !self.web_url.eq_ignore_ascii_case(&expected)
            || self.sha.is_empty()
            || self.diff_refs.is_some_and(|refs| refs.head_sha != self.sha)
        {
            return Err(ReadError::Failed(
                "GitLab returned a different merge request or head; refresh and retry".into(),
            ));
        }
        // GitLab can cap even the count ("1000+"). Never report a partial list as complete.
        let count = self.changes_count.and_then(|n| n.parse::<u64>().ok());
        let listed = self.changes.len() as u64;
        let files = count.unwrap_or(listed);
        if files < listed || (self.overflow && files == listed) {
            return Err(ReadError::Failed(
                "GitLab did not return a complete file count; view the diff on GitLab".into(),
            ));
        }
        let mut cutter = Cutter::new(limit);
        for change in self.changes {
            let diff = change.diff.as_deref().unwrap_or_default();
            if change.collapsed || change.too_large || diff.is_empty() {
                cutter.leave_out(LeftOutFile::new(change.new_path, 0, 0, LeftOutWhy::NoText));
                continue;
            }
            if diff.starts_with("--- ") {
                let old = quoted("a/", &change.old_path);
                let new = quoted("b/", &change.new_path);
                cutter.push(format!("diff --git {old} {new}\n").as_bytes());
            } else if !diff.as_bytes().starts_with(FILE_START) {
                return Err(ReadError::Failed(
                    "GitLab did not return a unified diff".into(),
                ));
            }

            cutter.push(diff.as_bytes());
            if !diff.ends_with('\n') {
                cutter.push(b"\n");
            }
        }
        Ok(Changes {
            head_oid: self.sha,
            files,
            cut: cutter.end(),
        })
    }
}

#[cfg(test)]
#[path = "operations_tests.rs"]
mod tests;
