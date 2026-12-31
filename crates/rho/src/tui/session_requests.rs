//! What a list of sessions asks the daemon to do with one this TUI does not
//! follow: hand it a message, or start another.

use crate::tui::daemon_failure::{ask, reach};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::{
    methods::{SessionNewQueried, SessionPromptQueried},
    ClientEnvironment, ContentBlock, DaemonFeature, PromptAuthor, SessionId, SessionNewParams,
    SessionNewQuery, SessionPart, SessionPromptParams, SessionPromptQuery,
};

use super::{daemon_failure::DaemonFailure, daemon_launch::DaemonLaunch};
use rho_daemon_link::daemon_client::Daemon;

/// Hands `text` to `session`: the turn under way reads it, else it starts the
/// next. Returns whether the daemon can have a turn read it; an earlier one
/// runs it after the turn.
pub(super) async fn message(
    daemon: Arc<Daemon>,
    session: SessionId,
    text: String,
) -> Result<bool, DaemonFailure> {
    let steers = reach(&daemon).await?.names(DaemonFeature::PromptSteers);
    send(&daemon, prompt_of(session, text).steering()).await?;
    Ok(steers)
}

/// Starts a turn of `session` on `text`, as the person at this TUI.
pub(super) async fn prompt(
    daemon: Arc<Daemon>,
    session: SessionId,
    text: String,
) -> Result<(), DaemonFailure> {
    send(&daemon, prompt_of(session, text)).await
}

fn prompt_of(session: SessionId, text: String) -> SessionPromptQuery {
    SessionPromptQuery::from(SessionPromptParams {
        session,
        content: vec![ContentBlock::Text { text }],
        timeout_ms: None,
        environment: ClientEnvironment::of_this_process(),
        idempotency_key: None,
        grant: None,
        author: PromptAuthor::Person,
    })
}

async fn send(daemon: &Daemon, query: SessionPromptQuery) -> Result<(), DaemonFailure> {
    // Nothing here shows what the session would warn of.
    let query = query.unattended();
    ask::<SessionPromptQueried>(daemon, &query)
        .await
        .map(|_| ())
}

/// What opens a session in `workspace`, in a git worktree of its own there
/// if `worktree`. It opens with `launch`'s setup, though always saved, and
/// in the followed session's workspace as the launch's agent too, so
/// attaching finds the agent the launch named; following a session there
/// already checked that agent. Another workspace may not define it, so a
/// session there runs as its default.
pub(super) fn new_session(
    launch: &DaemonLaunch,
    workspace: &Path,
    worktree: bool,
) -> SessionNewParams {
    let mut setup = launch.setup.clone();
    // Saved even under `--no-save`: no client follows it, so one kept in
    // memory alone is discarded once idle.
    setup.without.remove(&SessionPart::Saving);
    // The same directory however each path spells it: the daemon lists a
    // workspace canonicalized, and a typed path or the followed workspace's
    // need not be. A path that does not resolve is compared as written.
    let resolved = |path: &Path| -> PathBuf {
        rho_other_agents::paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    };
    let agent = (resolved(workspace) == resolved(&launch.cwd))
        .then(|| launch.agent.clone())
        .flatten();
    SessionNewParams {
        cwd: workspace.to_path_buf(),
        environment: ClientEnvironment::of_this_process(),
        agent,
        setup,
        parent: None,
        grant: None,
        worktree,
    }
}

/// Opens a session as `params` say.
pub(super) async fn open(daemon: &Daemon, params: &SessionNewParams) -> anyhow::Result<SessionId> {
    // Nothing here shows what the session would warn of.
    let query = SessionNewQuery::from(params.clone()).unattended();
    let opened = ask::<SessionNewQueried>(daemon, &query).await?;
    // Nothing runs in a checkout the person kept it out of.
    rho_sessions::worktree::require(params.worktree, opened.worktree.as_ref())?;
    Ok(opened.session)
}
