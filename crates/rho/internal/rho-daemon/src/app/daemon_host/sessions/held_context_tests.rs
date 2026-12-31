use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{HeldContext, UnsentContext};
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        test_sessions::{load, Load},
        Sessions,
    },
};
use rho_pull_requests::ScriptedForge;
use rho_sessions::app::prompt_content::PromptContext;

// Covers: context an agent's session held reaches the first model turn on
// rho's loop, also when a turn before it ended unsent or the daemon went away
// in between, and only that one.
// Kills: a move to rho's loop that deletes the context before a turn sent it.
// Owner: daemon sessions (held context).
#[tokio::test]
async fn context_an_agent_left_stays_on_disk_until_rhos_loop_sent_it() {
    let (root, home, folder) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    let left = PromptContext::of("the client's context");
    drop(UnsentContext::take_kept(
        &session,
        folder.path(),
        left.clone(),
    ));
    let reopened = || *session.lock_held_context() = HeldContext::in_folder(folder.path());
    let next = || UnsentContext::take(&Arc::clone(&session), PromptContext::default());

    reopened();
    drop(next());
    reopened();
    let sent = next().send();
    let after = next().send();
    reopened();
    let once_more = next().send();

    assert_eq!(
        (sent, after, once_more),
        (left, PromptContext::default(), PromptContext::default())
    );
}
