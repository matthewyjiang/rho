//! What a Devin run needs of the person's workspace. Devin works on its own
//! cloud VM, which sees only what the workspace has pushed, so a run starts
//! only on a clean checkout whose branch is all pushed, and tells Devin
//! which branch and commit that is. Claude Code and Antigravity work in the
//! workspace itself, so this is Devin's alone.

use std::path::Path;

use crate::git::published::{self, Checkout, Published, Unpublished};
use crate::session_environment::Ambient;

/// The note a run's prompt carries about the workspace at `cwd`, read by
/// git as `environment` runs it, or why the run must not start: work
/// there Devin could not see.
pub(super) async fn note(cwd: &Path, environment: &Ambient) -> anyhow::Result<String> {
    let checkout = published::read(cwd, &environment.to_client())
        .await
        .map_err(|error| anyhow::anyhow!("could not read the workspace's git state: {error}"))?;
    match checkout {
        Checkout::Published(published) => Ok(published_note(&published)),
        Checkout::NotARepository => Ok(tagged(
            "The person's workspace is in no git repository, so none of it reaches you.",
        )),
        Checkout::Unpublished(unpublished) => anyhow::bail!(
            "devin works on its own cloud VM, which sees only what is pushed: {}",
            refusal(&unpublished)
        ),
    }
}

/// What to do before Devin can see the workspace's work.
fn refusal(unpublished: &Unpublished) -> String {
    match unpublished {
        Unpublished::Detached => {
            "the workspace has no branch checked out; check out a branch and push it first".into()
        }
        Unpublished::Changes { branch } => format!(
            "the workspace has changes nobody committed; commit them and push `{branch}` first"
        ),
        Unpublished::NoUpstream { branch } => {
            format!("`{branch}` has no upstream; push `{branch}` first")
        }
        Unpublished::Ahead {
            branch,
            upstream,
            commits,
        } => {
            let commits = match commits {
                1 => "1 commit".to_owned(),
                many => format!("{many} commits"),
            };
            format!("`{branch}` has {commits} `{upstream}` lacks; push `{branch}` first")
        }
    }
}

fn published_note(published: &Published) -> String {
    let Published {
        branch,
        upstream,
        commit,
        repository,
    } = published;
    let place = match repository {
        Some(repository) => format!("branch `{branch}` of {repository}"),
        None => format!("branch `{branch}`"),
    };
    tagged(&format!(
        "The person's workspace is {place}, pushed to `{upstream}` at commit {commit}. \
To work on their code, check out `{branch}` at that commit. Push commits only to `{branch}`, \
and only when they ask you to."
    ))
}

/// `about` the workspace, with what every Devin run is told: where to run
/// things, and what its turn's last message is.
fn tagged(about: &str) -> String {
    format!(
        "<rho_workspace>\n{about} You can't see their machine: run everything on your own VM, \
and never ask for access to their machine. End your turn with your result: what you ran and \
what came of it.\n</rho_workspace>"
    )
}
