//! Pull requests through `gh api graphql`: one GraphQL query per
//! [`FetchPlan`], built with an alias for each repository (`r0`), branch
//! (`b0`), linked PR (`l0`) and PR read in full (`p0`), and read back by
//! those aliases. A repository the account can't see fails only its own
//! alias; the rest of the batch still answers.

mod pull;

use std::fmt::Write as _;

use serde_json::Value;

use self::pull::{GhDetail, GhSummary};
use super::{
    gh::{classify, Ended, ReadError},
    model::{Batch, Budget, FetchPlan, Found, Head, RepoId},
};

/// The most summary lookups, branches and links together, that one query
/// asks: a tripwire at the largest batch measured. On 2026-12-23
/// (matthewyjiang/rho), 100 links cost 1 point, and 100 branches, each of
/// which reads up to [`BRANCH_PRS`], cost 6 points in 2.0 to 3.2 s (51 KB).
/// Whether each merges cleanly and its review cost no point of these.
pub(crate) const SUMMARIES_PER_QUERY: usize = 100;

/// The most full details one query asks: a tripwire at the largest batch
/// measured. On 2026-12-23 (matthewyjiang/rho), 1 detail cost 1 point, 10
/// cost 7, and 25 cost 17 in 3.2 s (443 KB); with 100 branches in the same
/// query, the most [`split`] puts in one, 23 points in 6.2 s (494 KB), a
/// tenth of [`super::gh::DEADLINE`]. GitHub counts the lists a query asks
/// for, 100 to a point, and the newest comments of each of [`DETAIL`]'s 30
/// threads (`latest`) are 30 of a detail's: without them 25 cost 10.
pub(crate) const DETAILS_PER_QUERY: usize = 25;

/// `plan` as the plans to send it in, each within [`SUMMARIES_PER_QUERY`]
/// and [`DETAILS_PER_QUERY`]; none for an empty plan. Nothing is dropped:
/// past either limit, the caller sends more than one query, and should log
/// how many.
pub(crate) fn split(plan: FetchPlan) -> Vec<FetchPlan> {
    let FetchPlan {
        branches,
        links,
        details,
    } = plan;
    let mut branches = branches.into_iter();
    let mut links = links.into_iter();
    let mut details = details.into_iter();
    let mut plans = Vec::new();
    loop {
        let branches: Vec<_> = branches.by_ref().take(SUMMARIES_PER_QUERY).collect();
        let room = SUMMARIES_PER_QUERY - branches.len();
        let links: Vec<_> = links.by_ref().take(room).collect();
        let details: Vec<_> = details.by_ref().take(DETAILS_PER_QUERY).collect();
        let plan = FetchPlan {
            branches,
            links,
            details,
        };
        if plan.is_empty() {
            return plans;
        }
        plans.push(plan);
    }
}

/// The PRs a branch's lookup reads, newest first, to find the one from the
/// repository itself: forks' PRs from a branch of the same name, such as
/// `patch-1`, come back too. When all of these are forks', the lookup says
/// so rather than that there is none.
const BRANCH_PRS: usize = 5;

/// What a summary reads of each PR.
const SUMMARY: &str = "fragment Summary on PullRequest {
  number title url state isDraft isCrossRepository createdAt mergedAt updatedAt headRefOid
  mergeable reviewDecision
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
}
";

/// What a full read takes of a PR. rho-ui measured its first 50 checks
/// (far past the 2 rho-ui's CI runs) and its newest 30 comments, 30
/// reviews and 30 threads of 10 comments each at one point a query, on
/// rust-lang/rust#137944 (210 comments, 129 reviews, 84 threads), read in
/// 1.5 s; whether it merges cleanly cost nothing more. Batches of all it
/// asks now were measured on 2026-12-23 (see [`DETAILS_PER_QUERY`]), and
/// the poller logs each query's `rateLimit.cost`. How the repository lets
/// it merge cost nothing more (rho-ui measured it on matthewyjiang/rho-ui#35:
/// still 1 point, 0.46 s). A new comment updates the PR's `updatedAt`
/// (cli/cli#10513: comment 20:42:15, update 20:42:16), so a summary read
/// sees it. Each post's author's picture, at 72 pixels (drawn at 24 and
/// sharp to a display scale of 3), cost nothing more either (rho-ui
/// measured it on cli/cli#14578). Neither did the head commit's first 100
/// check suites, which tell a workflow queued before its first job: on
/// 2026-11-26, 25 details of matthewyjiang/rho cost 17 points with them and
/// without, each head having at most 12 suites.
const DETAIL: &str = "fragment Detail on PullRequest {
  ...Summary
  body author { login } headRefName baseRefName additions deletions changedFiles
  mergedBy { login } mergeCommit { oid }
  repository { mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed viewerDefaultMergeMethod }
  commits(last: 1) { nodes { commit {
    checkSuites(first: 100) { totalCount nodes { id status workflowRun { id } } }
    statusCheckRollup { state contexts(first: 50) { totalCount nodes {
      __typename
      ... on CheckRun {
        name status conclusion detailsUrl checkSuite { id workflowRun { workflow { name } } }
      }
      ... on StatusContext { context state targetUrl }
    } } }
  } } }
  comments(last: 30) { totalCount nodes { ...Post } }
  reviews(last: 30) { totalCount nodes {
    id author { login avatarUrl(size: 72) } authorAssociation body state submittedAt url
  } }
  reviewThreads(last: 30) { totalCount nodes {
    id isResolved isOutdated path line diffSide subjectType
    comments(first: 10) { totalCount nodes { ...Post } }
    latest: comments(last: 5) { nodes { ...Post } }
  } }
}
fragment Post on Comment {
  id author { login avatarUrl(size: 72) } authorAssociation body createdAt publishedAt
  ... on IssueComment { url } ... on PullRequestReviewComment { url state }
}
";

/// Whether each check of PR `number` must pass for it to merge, under the
/// alias `gate`. `isRequired` takes the PR's number, which a fragment
/// can't, so each detail asks with its own. It reads the same contexts as
/// [`DETAIL`], in the same order.
fn gate(number: u32) -> String {
    format!(
        "gate: commits(last: 1) {{ nodes {{ commit {{ statusCheckRollup {{ contexts(first: 50) {{ \
         nodes {{ __typename \
         ... on CheckRun {{ name isRequired(pullRequestNumber: {number}) }} \
         ... on StatusContext {{ context isRequired(pullRequestNumber: {number}) }} \
         }} }} }} }} }} }}"
    )
}

/// The repositories `plan` names, each once, in the order it first names
/// them: their aliases' order.
fn repos(plan: &FetchPlan) -> Vec<&RepoId> {
    let mut repos: Vec<&RepoId> = Vec::new();
    let named = plan
        .branches
        .iter()
        .map(|branch| &branch.repo)
        .chain(plan.links.iter().map(|id| &id.repo))
        .chain(plan.details.iter().map(|id| &id.repo));
    for repo in named {
        if !repos.contains(&repo) {
            repos.push(repo);
        }
    }
    repos
}

/// The query for `plan`. Fragments are only defined where used, as GitHub
/// refuses a query that defines one it doesn't use.
pub(crate) fn query(plan: &FetchPlan) -> String {
    let mut query =
        String::from("query {\n  viewer { login }\n  rateLimit { cost remaining resetAt }\n");
    // Writing to a String can't fail.
    for (ix, repo) in repos(plan).into_iter().enumerate() {
        let _ = writeln!(
            query,
            "  r{ix}: repository(owner: {}, name: {}) {{\n    defaultBranchRef {{ name }}",
            literal(&repo.owner),
            literal(&repo.name)
        );
        for (ix, branch) in plan.branches.iter().enumerate() {
            // Only an adapter is asked by commit (`checkout::resolve`).
            if let (true, Head::Branch(name)) = (branch.repo == *repo, &branch.head) {
                let _ = writeln!(
                    query,
                    "    b{ix}: pullRequests(headRefName: {}, first: {BRANCH_PRS}, orderBy: \
                     {{field: UPDATED_AT, direction: DESC}}) {{ nodes {{ ...Summary }} }}",
                    literal(name)
                );
            }
        }
        for (ix, id) in plan.links.iter().enumerate() {
            if id.repo == *repo {
                let number = id.number;
                let _ = writeln!(
                    query,
                    "    l{ix}: pullRequest(number: {number}) {{ ...Summary }}"
                );
            }
        }
        for (ix, id) in plan.details.iter().enumerate() {
            if id.repo == *repo {
                let number = id.number;
                let gate = gate(number);
                let _ = writeln!(
                    query,
                    "    p{ix}: pullRequest(number: {number}) {{ ...Detail {gate} }}"
                );
            }
        }
        query.push_str("  }\n");
    }
    query.push_str("}\n");
    if !plan.is_empty() {
        query.push_str(SUMMARY);
    }
    if !plan.details.is_empty() {
        query.push_str(DETAIL);
    }
    query
}

/// `text` as a GraphQL string: JSON's escapes are GraphQL's.
fn literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// What `gh` answered to `plan`'s query: its output `stdout` and its error
/// output `stderr`.
///
/// # Errors
///
/// When `gh` answered nothing usable: why, and whether its account is
/// signed out.
pub(crate) fn parse(plan: &FetchPlan, stdout: &[u8], stderr: &str) -> Result<Batch, ReadError> {
    let stderr = stderr.trim();
    let response: Value = match serde_json::from_slice(stdout) {
        Ok(response) => response,
        Err(_) if !stderr.is_empty() => return Err(classify(Ended::Said(stderr))),
        Err(why) => return Err(ReadError::Failed(format!("gh's answer isn't JSON: {why}"))),
    };
    let Some(data) = response.get("data").filter(|data| data.is_object()) else {
        let messages: Vec<&str> = response["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|error| error["message"].as_str())
            .collect();
        let why = if messages.is_empty() {
            stderr.to_owned()
        } else {
            messages.join(" ")
        };
        if why.is_empty() {
            return Err(ReadError::Failed(
                "GitHub answered with neither data nor errors".to_owned(),
            ));
        }
        return Err(classify(Ended::Said(&why)));
    };
    let errors = response["errors"].as_array().map_or(&[][..], Vec::as_slice);
    batch(plan, data, errors)
}

/// The answer to `plan` in `data`, by its aliases. A repository the
/// account can't see, as `errors` says of its alias, is missing; a PR
/// number with no PR reads as none; a check whose `gate` failed reads as
/// not saying whether it is required; any other error fails the whole
/// answer, as does one that doesn't read.
fn batch(plan: &FetchPlan, data: &Value, errors: &[Value]) -> Result<Batch, ReadError> {
    let repos = repos(plan);
    let mut batch = Batch {
        budget: budget(&data["rateLimit"]),
        ..Batch::default()
    };
    let viewer = data["viewer"]["login"].as_str();
    for error in errors {
        let message = error["message"]
            .as_str()
            .unwrap_or("GitHub refused the query.");
        let alias = match error["path"].as_array().map(Vec::as_slice) {
            Some([Value::String(alias)]) => alias.as_str(),
            // GitHub says so of a PR number with no PR, such as a typo in a
            // link, and answers its alias with null.
            Some([Value::String(_), Value::String(pr)])
                if error["type"] == "NOT_FOUND" && pr.starts_with(['l', 'p']) =>
            {
                continue;
            }
            // GitHub answers the check's `gate` node with null.
            Some([Value::String(_), Value::String(pr), Value::String(field), ..])
                if pr.starts_with('p') && field == "gate" =>
            {
                continue;
            }
            _ => return Err(ReadError::Failed(message.to_owned())),
        };
        let repo = alias
            .strip_prefix('r')
            .and_then(|ix| ix.parse::<usize>().ok())
            .and_then(|ix| repos.get(ix));
        match (repo, error["type"].as_str()) {
            (Some(repo), Some("NOT_FOUND" | "FORBIDDEN")) => {
                batch.missing.push(((*repo).clone(), message.to_owned()));
            }
            _ => return Err(ReadError::Failed(message.to_owned())),
        }
    }
    let unreadable =
        |why: serde_json::Error| ReadError::Failed(format!("GitHub's answer didn't read: {why}"));
    for (ix, repo) in repos.into_iter().enumerate() {
        if batch.missing.iter().any(|(missing, _)| missing == repo) {
            continue;
        }
        let answer = &data[format!("r{ix}")];
        let default = answer["defaultBranchRef"]["name"]
            .as_str()
            .map(str::to_owned);
        batch.default_branches.push((repo.clone(), default));
        for (ix, branch) in plan.branches.iter().enumerate() {
            if branch.repo != *repo {
                continue;
            }
            if let Head::Commit { .. } = branch.head {
                batch.branches.push((branch.clone(), Found::None));
                continue;
            }
            let nodes = answer[format!("b{ix}")]["nodes"].clone();
            let found: Vec<GhSummary> = serde_json::from_value(nodes).map_err(unreadable)?;
            batch.branches.push((branch.clone(), pick(repo, found)));
        }
        for (ix, id) in plan.links.iter().enumerate() {
            if id.repo != *repo {
                continue;
            }
            // A linked PR may be a fork's.
            let read: Option<GhSummary> =
                serde_json::from_value(answer[format!("l{ix}")].clone()).map_err(unreadable)?;
            let found = read.map_or(Found::None, |read| {
                Found::Pr(Box::new(read.into_summary(repo)))
            });
            batch.links.push((id.clone(), found));
        }
        for (ix, id) in plan.details.iter().enumerate() {
            if id.repo != *repo {
                continue;
            }
            let read: Option<GhDetail> =
                serde_json::from_value(answer[format!("p{ix}")].clone()).map_err(unreadable)?;
            let detail = read.map(|read| read.into_detail(repo, viewer));
            batch.details.push((id.clone(), detail));
        }
    }
    Ok(batch)
}

fn budget(rate_limit: &Value) -> Option<Budget> {
    let remaining = u32::try_from(rate_limit["remaining"].as_u64()?).ok()?;
    let resets_at = unix_seconds(rate_limit["resetAt"].as_str()?)?;
    let cost = rate_limit["cost"]
        .as_u64()
        .and_then(|cost| u32::try_from(cost).ok());
    Some(Budget {
        remaining,
        resets_at,
        cost,
    })
}

/// Unix seconds from GitHub's `2026-11-15T06:18:47Z`.
fn unix_seconds(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp())
}

/// A branch's PR among `found`, newest first: one from the repository
/// itself, not a fork's of the same name, preferring one still open.
fn pick(repo: &RepoId, found: Vec<GhSummary>) -> Found {
    let read = found.len();
    let own: Vec<GhSummary> = found
        .into_iter()
        .filter(|pr| !pr.is_cross_repository)
        .collect();
    let open = own.iter().position(|pr| pr.state == "OPEN").unwrap_or(0);
    match own.into_iter().nth(open) {
        Some(pr) => Found::Pr(Box::new(pr.into_summary(repo))),
        None if read == BRANCH_PRS => Found::OnlyForks(BRANCH_PRS),
        None => Found::None,
    }
}

#[cfg(test)]
#[path = "gh_query_tests.rs"]
mod tests;
