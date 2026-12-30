//! What a pull request changes, read from GitHub or a GitHub Enterprise
//! host with `gh api`.
//!
//! `compare` of the pull request's base and head commits, as a diff, is read
//! by commit, so what comes is what `head_oid` says. It serves forks,
//! deleted ones too, and merged and closed pull requests. It gave exactly as
//! many files as GitHub counts for each of 746 pull requests, 556 of them
//! with merges in their branch and 249 whose base had changed (2026-12-24).
//! Unlike the pull request's own diff (300 files, HTTP 406), it has no limit
//! on files: it gave the 4,495 of kubernetes/kubernetes#24242 in 1.5 s.
//!
//! When GitHub refuses, as for a diff that takes it too long (HTTP 422) or
//! two commits with no common ancestor (HTTP 404), or the counts differ, the
//! pull request's list of files says what each changes ([`super::listed`]).

use std::path::Path;

use futures_util::{stream, StreamExt as _, TryStreamExt as _};
use rho_protocol::{methods::PullRequestId, ClientEnvironment, ErrorCode, RpcError};
use serde::{de::DeserializeOwned, Deserialize};

use super::{
    gh_command,
    listed::{self, ListedFile},
};
use crate::{gh_failure, is_http_refusal, Changes, Cutter};
use rho_host_process::supervised_command::{supervised_feed, supervised_output};

/// The most files GitHub gives on one page of a list.
const PER_PAGE: usize = 100;

/// The most pages GitHub's list of a pull request's files has: it ends at
/// 3,000 files.
const MOST_PAGES: u64 = 30;

/// How many pages of the list are read at a time. One by one, the 30 pages
/// of NixOS/nixpkgs#607031 took 40 s, most of the call's time; five at a
/// time took 8 s (2026-12-24).
const PAGES_AT_ONCE: usize = 5;

/// The parts read of a pull request.
#[derive(Deserialize)]
struct PullRequest {
    base: Commit,
    head: Commit,
    changed_files: u64,
}

#[derive(PartialEq, Eq, Deserialize)]
struct Commit {
    sha: String,
}

/// What `pull_request` changes, its patch cut to `limit` bytes.
pub(super) async fn read(
    gh: &Path,
    environment: &ClientEnvironment,
    pull_request: &PullRequestId,
    limit: u64,
) -> Result<Changes, RpcError> {
    let api = Api {
        gh,
        environment,
        pull_request,
    };
    let now = api.pull_request().await?;
    match api.compare(&now, limit).await? {
        Some(changes) => Ok(changes),
        None => api.listed(now, limit).await,
    }
}

/// `gh api` on one pull request's repository.
pub(super) struct Api<'a> {
    pub(super) gh: &'a Path,
    pub(super) environment: &'a ClientEnvironment,
    pub(super) pull_request: &'a PullRequestId,
}

impl Api<'_> {
    /// `gh api` of `path` in the repository.
    fn command(&self, path: &str) -> tokio::process::Command {
        let PullRequestId {
            host, owner, name, ..
        } = self.pull_request;
        let mut command = gh_command(self.gh, self.environment);
        command
            .arg("api")
            .arg(format!("--hostname={host}"))
            .arg(format!("repos/{owner}/{name}/{path}"));
        command
    }

    /// What `gh api` of `path` in the repository answers.
    pub(super) async fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T, RpcError> {
        let output = supervised_output(&mut self.command(path)).await;
        let output = output.map_err(|error| self.unstarted(&error))?;
        if !output.status.success() {
            return Err(RpcError::new(
                ErrorCode::HostCallFailed,
                gh_failure(&output.stderr, output.status),
            ));
        }
        serde_json::from_slice(&output.stdout).map_err(|error| {
            RpcError::new(
                ErrorCode::HostCallFailed,
                format!("Couldn't read what GitHub answered: {error}"),
            )
        })
    }

    fn unstarted(&self, error: &std::io::Error) -> RpcError {
        RpcError::new(
            ErrorCode::HostCallFailed,
            format!("Couldn't run {}: {error}", self.gh.display()),
        )
    }

    async fn pull_request(&self) -> Result<PullRequest, RpcError> {
        self.json(&format!("pulls/{}", self.pull_request.number))
            .await
    }

    async fn page(&self, page: u64) -> Result<Vec<ListedFile>, RpcError> {
        let number = self.pull_request.number;
        self.json(&format!(
            "pulls/{number}/files?per_page={PER_PAGE}&page={page}"
        ))
        .await
    }

    /// The whole list of files. Its end is a page that isn't full, not
    /// `changed_files`: a file that turned into a link has two entries and
    /// counts as one file there.
    async fn entries(&self) -> Result<Vec<ListedFile>, RpcError> {
        let mut entries = Vec::new();
        let mut pages = stream::iter(1..=MOST_PAGES)
            .map(|page| self.page(page))
            .buffered(PAGES_AT_ONCE);
        while let Some(page) = pages.try_next().await? {
            let last = page.len() < PER_PAGE;
            entries.extend(page);
            if last {
                break;
            }
        }
        Ok(entries)
    }

    /// The changes from where the head of `now` left its base, or `None`
    /// when GitHub refuses, or gives fewer or more files than the pull
    /// request changes: more could be the base's own changes, shown as the
    /// pull request's.
    async fn compare(&self, now: &PullRequest, limit: u64) -> Result<Option<Changes>, RpcError> {
        let (base, head) = (&now.base.sha, &now.head.sha);
        let mut command = self.command(&format!("compare/{base}...{head}"));
        command.arg("--header=Accept: application/vnd.github.diff");
        let mut cutter = Cutter::new(limit);
        let ran = supervised_feed(&mut command, |bytes| cutter.push(bytes)).await;
        let ran = ran.map_err(|error| self.unstarted(&error))?;
        if !ran.status.success() {
            let why = gh_failure(&ran.stderr, ran.status);
            if is_http_refusal(&why) {
                tracing::debug!(target: "rho_coding_agent::app::pull_requests::provider::github", why, "GitHub gave no diff, so its list of files is read");
                return Ok(None);
            }
            return Err(RpcError::new(ErrorCode::HostCallFailed, why));
        }
        let cut = cutter.end();
        if cut.seen != now.changed_files {
            tracing::warn!(target: "rho_coding_agent::app::pull_requests::provider::github",
                files = cut.seen,
                changed = now.changed_files,
                "GitHub's diff has another number of files than the pull request changes, so its list of files is read"
            );
            return Ok(None);
        }
        Ok(Some(Changes {
            head_oid: head.clone(),
            files: cut.seen,
            cut,
        }))
    }

    /// The changes as the pull request's list of files gives them. The list
    /// names no commits, so the base and the head must be the same before and
    /// after: `now` is the pull request before. Read again once when they
    /// aren't.
    async fn listed(&self, now: PullRequest, limit: u64) -> Result<Changes, RpcError> {
        let mut before = now;
        for _ in 0..2 {
            let entries = self.entries().await?;
            let after = self.pull_request().await?;
            if (&after.base, &after.head) == (&before.base, &before.head) {
                let cut = listed::cut(entries, limit);
                return Ok(Changes {
                    head_oid: after.head.sha,
                    // The list ends at 3,000 files.
                    files: after.changed_files.max(cut.seen),
                    cut,
                });
            }
            before = after;
        }
        Err(RpcError::new(
            ErrorCode::HostCallFailed,
            "The pull request's head or base moved twice while its files were read. Try again.",
        ))
    }
}
