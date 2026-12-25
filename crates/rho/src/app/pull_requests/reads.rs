//! What reads of the forge learned ([`Reads`]): of each pull request, of
//! each branch, and of each repository's default branch. [`read_into`]
//! sends a plan through the service's [`Reader`] in as many queries as it
//! takes, and [`keep`] keeps what came back in the service's state.

use std::collections::{HashMap, HashSet};

use super::{
    adapter::run::{AdapterFailed, FailedAs},
    gh::ReadError,
    model::{Batch, BranchId, FetchPlan, Found, PrDetail, PrId, PrSummary, RepoId},
    reader::Reader,
    service::{DefaultBranch, State, Trouble},
};

/// What one read learned of one pull request.
pub(super) enum Read {
    /// Its summary only: it did not change, its detail could not follow,
    /// or a branch lookup found it. Boxed, as a detail is: a summary is
    /// several times the size of a refusal or a failure.
    Summary(Box<PrSummary>),
    /// Boxed: a detail is several times the size of the other reads.
    Detail(Box<PrDetail>),
    /// The forge answered without it: no such PR, or one the account can't
    /// see, in the forge's words.
    Refused(String),
    Failed(ReadError),
}

/// What reads learned: of each pull request, of each branch, and of each
/// repository's default branch.
#[derive(Default)]
pub(super) struct Reads {
    pub(super) prs: HashMap<PrId, Read>,
    pub(super) branches: HashMap<BranchId, Result<Found, Trouble>>,
    pub(super) default_branches: HashMap<RepoId, Option<String>>,
    /// [`Batch::out_of_reach`] of the last query.
    pub(super) out_of_reach: Option<ReadError>,
}

impl Reads {
    /// Adds what a later read learned, which replaces what this one says,
    /// except that a later summary of a PR never replaces its earlier
    /// detail: on a host split into several queries, a branch lookup in a
    /// later query can find a PR whose detail an earlier one read, and the
    /// tick evaluates watches only against a detail.
    fn extend(&mut self, later: Self) {
        for (pr, read) in later.prs {
            let earlier_detail = matches!(self.prs.get(&pr), Some(Read::Detail(_)));
            let replaces = match read {
                Read::Summary(_) => !earlier_detail,
                Read::Detail(_) | Read::Refused(_) | Read::Failed(_) => true,
            };
            if replaces {
                self.prs.insert(pr, read);
            }
        }
        self.branches.extend(later.branches);
        self.default_branches.extend(later.default_branches);
    }

    /// Adds that `host` answered nothing of `plan`, for `error`, and logs it.
    pub(super) fn fail(&mut self, host: &str, plan: &FetchPlan, error: &ReadError) {
        match error {
            // Its message may hold what the adapter said.
            ReadError::Adapter(AdapterFailed { kind, .. }) => {
                tracing::warn!(host, error = %kind, "could not read pull requests");
            }
            ReadError::NotInstalled(_)
            | ReadError::SignedOut(_)
            | ReadError::NoForge(_)
            | ReadError::Failed(_) => {
                tracing::warn!(host, %error, "could not read pull requests");
            }
        }
        for branch in &plan.branches {
            let failed = Err(Trouble::Failed(error.clone()));
            self.branches.insert(branch.clone(), failed);
        }
        for pr in plan.links.iter().chain(&plan.details) {
            self.prs.insert(pr.clone(), Read::Failed(error.clone()));
        }
    }
}

/// After this many reads in a row that say the forge is out of reach
/// ([`Batch::out_of_reach`]), the rest fails unasked: each may take as long as
/// a call may to say the same. One alone may have asked only what hangs.
pub(super) const SILENT_READS: usize = 2;

/// Reads `plan` from `reader`'s host into `reads`, in as many queries as
/// its forge splits it into, while the host's budget allows.
pub(super) async fn read_into(reader: &mut Reader, plan: FetchPlan, now: u64, reads: &mut Reads) {
    let host = reader.host().to_owned();
    if plan.is_empty() || reader.paused(now).is_some() {
        return;
    }
    let forge = match reader.forge().await {
        Ok(forge) => forge,
        Err(error) => return reads.fail(&host, &plan, &error),
    };
    let plans = forge.split(plan);
    if plans.len() > 1 {
        tracing::info!(
            host,
            queries = plans.len(),
            "reading this host's pull requests takes more than one query"
        );
    }
    let mut silent = 0;
    for plan in plans {
        let given_up = reads.out_of_reach.clone();
        if let Some(error) = given_up.filter(|_| silent >= SILENT_READS) {
            reads.fail(&host, &plan, &error);
            continue;
        }
        if reader.paused(now).is_some() {
            return;
        }
        reads.out_of_reach = match reader.read(&*forge, &plan).await {
            Ok(mut batch) => {
                let out_of_reach = batch.out_of_reach.take();
                reads.extend(answer(&plan, batch));
                out_of_reach
            }
            Err(error) => {
                reads.fail(&host, &plan, &error);
                matches!(error, ReadError::Adapter(_)).then_some(error)
            }
        };
        silent = if reads.out_of_reach.is_some() {
            silent + 1
        } else {
            0
        };
    }
}

/// Keeps what `reads` learned at `now` in `state`, each PR and branch
/// counted as asked at `now`.
pub(super) fn keep(state: &mut State, reads: &Reads, now: u64) {
    for (repo, name) in &reads.default_branches {
        let observed = DefaultBranch {
            name: name.clone(),
            at: now,
        };
        state.default_branches.insert(repo.clone(), observed);
    }
    for (branch, answered) in &reads.branches {
        let read = state.branches.entry(branch.clone()).or_default();
        read.asked_at = Some(now);
        match answered {
            Ok(found) => {
                read.found = Some(found.clone());
                read.trouble = None;
            }
            Err(trouble) => read.trouble = Some(trouble.clone()),
        }
    }
    for (pr, read) in &reads.prs {
        let snapshot = state.snapshots.entry(pr.clone()).or_default();
        snapshot.asked_at = Some(now);
        match read {
            Read::Summary(summary) => snapshot.saw_summary(PrSummary::clone(summary), now),
            Read::Detail(detail) => snapshot.saw_detail(PrDetail::clone(detail), now),
            Read::Refused(why) => snapshot.trouble = Some(Trouble::Refused(why.clone())),
            Read::Failed(error) => snapshot.trouble = Some(Trouble::Failed(error.clone())),
        }
    }
}

/// What `batch` says of each branch and PR `plan` asked for. A branch's PR
/// reads as that PR's summary too. A branch or PR the answer left out
/// entirely reads as a failed read, which keeps a watch's refusal count
/// where it is.
fn answer(plan: &FetchPlan, batch: Batch) -> Reads {
    let Batch {
        budget: _,
        default_branches,
        branches,
        links,
        details,
        missing,
        failed_branches,
        failed_prs,
        out_of_reach: _,
    } = batch;
    let refused = |repo: &RepoId| {
        missing
            .iter()
            .find(|(missing, _)| missing == repo)
            .map(|(_, why)| why.clone())
    };
    let mut reads = Reads {
        default_branches: default_branches.into_iter().collect(),
        ..Reads::default()
    };
    let mut found: HashMap<BranchId, Found> = branches.into_iter().collect();
    for branch in &plan.branches {
        let answered = found
            .remove(branch)
            .ok_or_else(|| match refused(&branch.repo) {
                Some(why) => Trouble::Refused(why),
                None => Trouble::Failed(ReadError::Failed(format!(
                    "GitHub's answer left out the branch {}",
                    branch.head
                ))),
            });
        if let Ok(Found::Pr(summary)) = &answered {
            reads
                .prs
                .insert(summary.id.clone(), Read::Summary(summary.clone()));
        }
        reads.branches.insert(branch.clone(), answered);
    }
    for (branch, error) in failed_branches {
        reads.branches.insert(branch, Err(trouble(error)));
    }
    let mut answered: HashMap<PrId, Read> = HashMap::new();
    for (pr, found) in links {
        let read = match found {
            Found::Pr(summary) => Read::Summary(summary),
            Found::None | Found::OnlyForks(_) => Read::Refused(no_such(&pr)),
        };
        answered.insert(pr, read);
    }
    for (pr, detail) in details {
        let read = detail.map_or_else(
            || Read::Refused(no_such(&pr)),
            |detail| Read::Detail(Box::new(detail)),
        );
        answered.insert(pr, read);
    }
    for (pr, error) in failed_prs {
        let read = match trouble(error) {
            Trouble::Refused(why) => Read::Refused(why),
            Trouble::Failed(error) => Read::Failed(error),
        };
        answered.insert(pr, read);
    }
    let mut asked = HashSet::new();
    for pr in plan.links.iter().chain(&plan.details) {
        if !asked.insert(pr) {
            continue;
        }
        let read = answered
            .remove(pr)
            .unwrap_or_else(|| match refused(&pr.repo) {
                Some(why) => Read::Refused(why),
                None => Read::Failed(ReadError::Failed(format!("GitHub's answer left out {pr}"))),
            });
        reads.prs.insert(pr.clone(), read);
    }
    reads
}

/// Why one branch or PR failed alone. An adapter that says there is no such
/// thing answered, as `gh` does without it.
fn trouble(error: ReadError) -> Trouble {
    match error {
        ReadError::Adapter(AdapterFailed {
            kind: FailedAs::NotFound,
            message,
        }) => Trouble::Refused(message),
        error => Trouble::Failed(error),
    }
}

fn no_such(pr: &PrId) -> String {
    format!("This account cannot see pull request {pr}")
}

#[cfg(test)]
#[path = "reads_tests.rs"]
mod tests;
