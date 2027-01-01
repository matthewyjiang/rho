use std::sync::Arc;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{HeldContext, UnsentContext};
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        acp_turns::settings::{self, tests::claude_code},
        test_sessions::{load, Load},
        Sessions,
    },
};
use rho_other_agents::subagent::ATTACHMENT_FILE_NAME;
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

// Covers: context that waits for a model turn when its session is handed to
// an agent reaches that agent, whether a turn on rho's loop or an earlier stay
// on the agent left it, and one turn on rho's loop when the handoff fails,
// also when it fails between clearing the folder and filling the new one.
// Kills: a handoff that leaves the context in memory, or that has it nowhere
// on disk while it replaces the earlier stay's folder.
// Owner: daemon sessions (held context).
#[tokio::test]
async fn waiting_context_moves_to_the_agent_with_the_session() {
    let (root, home, kept) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    let folder = kept.path().join("agent");
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    let session = load(&sessions, &root, Load::Saved).await;
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join(ATTACHMENT_FILE_NAME), "journal").unwrap();
    let (stays, turns) = (
        PromptContext::of("the stay's context"),
        PromptContext::of("the turn's context"),
    );
    drop(UnsentContext::take_kept(&session, &folder, stays.clone()));
    drop(UnsentContext::take(&session, turns.clone()));

    session.keep_held_context_in(&folder).unwrap();
    super::move_out_of(&folder).unwrap();
    std::fs::rename(&folder, kept.path().join("agent-1")).unwrap();
    let cut_short = UnsentContext::take(&session, PromptContext::default()).held();
    std::fs::write(folder.join(ATTACHMENT_FILE_NAME), "journal").unwrap();
    settings::reset(&folder, &claude_code(root.path()), /*unanswered*/ None).unwrap();
    let agents = UnsentContext::take_kept(&session, &folder, PromptContext::default()).held();
    let next = || UnsentContext::take(&session, PromptContext::default()).send();

    let both = turns.after(stays);
    assert_eq!(
        (cut_short, agents, next(), next()),
        (both.clone(), both.clone(), both, PromptContext::default())
    );
}
