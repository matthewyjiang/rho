//! What a Devin run needs of the workspace rho runs it in, and what every
//! Devin run is told. Devin works on its own cloud VM, which sees only what
//! the workspace has pushed, so a run starts only on a clean checkout whose
//! branch is all pushed, and its prompt names that branch and commit, with
//! where to run things and what its turn ends with. Claude Code and
//! Antigravity work in the workspace itself, so this is Devin's alone.

use std::path::Path;

use crate::git::published::{self, Checkout, Published, Unpublished};
use crate::session_environment::Ambient;

/// The note a run's prompt carries about the workspace at `cwd`, read by
/// git as `environment` runs it, or why the run must not start, for people:
/// work there Devin could not see, or git that could not say.
pub(super) async fn note(cwd: &Path, environment: &Ambient) -> Result<String, String> {
    let checkout = published::read(cwd, &environment.to_client())
        .await
        .map_err(|error| format!("could not read the workspace's git state: {error}"))?;
    match checkout {
        Checkout::Published(published) => Ok(published_note(&published)),
        Checkout::NotARepository => Ok(tagged(
            "The workspace rho runs you for is in no git repository, so none of it reaches you.",
        )),
        Checkout::Unpublished(unpublished) => Err(format!(
            "devin works on its own cloud VM, which sees only what is pushed: {}",
            refusal(&unpublished)
        )),
    }
}

/// What to do before Devin can see the workspace's work.
fn refusal(unpublished: &Unpublished) -> String {
    match unpublished {
        Unpublished::Detached => {
            "the workspace has no branch checked out; check out a branch and push it first".into()
        }
        Unpublished::Changes { branch } => format!(
            "the workspace has changes nobody committed; commit, stash or ignore them, and push `{branch}` first"
        ),
        Unpublished::Unreachable { branch, upstream } => format!(
            "`{branch}` tracks `{upstream}`, which is on no remote Devin can reach; push `{branch}` to one first"
        ),
        Unpublished::NoUpstream { branch } => {
            format!("`{branch}` has no upstream; push `{branch}` first")
        }
        Unpublished::Ahead {
            branch,
            upstream,
            commits,
            behind,
        } => {
            let commits = match commits {
                1 => "1 commit".to_owned(),
                many => format!("{many} commits"),
            };
            match behind {
                0 => format!("`{branch}` has {commits} `{upstream}` lacks; push `{branch}` first"),
                _ => format!(
                    "`{branch}` has {commits} `{upstream}` lacks, and lacks some of its; pull or rebase onto `{upstream}`, then push `{branch}`"
                ),
            }
        }
    }
}

fn published_note(published: &Published) -> String {
    let Published {
        branch,
        remote_branch,
        commit,
        repository,
    } = published;
    // The remote may not have `branch` itself, as for a branch just made
    // from `remote_branch`.
    tagged(&format!(
        "The workspace rho runs you for is branch `{branch}`, at commit {commit}, which branch \
`{remote_branch}` of {repository} has. To work on its code, fetch `{remote_branch}` from \
{repository} and check out that commit as branch `{branch}`. Push commits only to \
`{branch}`, and only when asked to."
    ))
}

/// `about` the workspace, with what every Devin run is told: where to run
/// things, and what its turn's last message is.
fn tagged(about: &str) -> String {
    format!(
        "<rho_run>\n{about} You can't see the machine rho runs on: run everything on your own \
VM, and never ask for access to that machine. End your turn with your result: what you ran \
and what came of it.\n</rho_run>"
    )
}
