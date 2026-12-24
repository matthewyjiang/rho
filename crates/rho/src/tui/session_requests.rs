//! What a list of sessions asks the daemon to do with one this TUI does not
//! follow: hand it a message, or start another.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::{
    methods::{SessionNew, SessionPrompt, SessionSteer},
    ClientEnvironment, ContentBlock, ErrorCode, PromptAuthor, SessionId, SessionNewParams,
    SessionPart, SessionPromptParams, SessionSteerParams,
};

use super::daemon_launch::DaemonLaunch;
use crate::app::daemon_client::{Daemon, DaemonError};

/// Hands `text` to `session`: steers its turn when one is `under_way`,
/// else starts its next. The list that said which may be out of date, so
/// a turn that ended or began since takes the message the other way.
pub(super) async fn message(
    daemon: Arc<Daemon>,
    session: SessionId,
    text: String,
    under_way: bool,
) -> Result<(), DaemonError> {
    let steer = |daemon: Arc<Daemon>, session: SessionId, text: String| async move {
        let params = SessionSteerParams { session, text };
        daemon.request::<SessionSteer>(&params).await.map(|_| ())
    };
    let refused_as = |error: &DaemonError, code: ErrorCode| matches!(error, DaemonError::Request(error) if error.error_code() == Some(code));
    if under_way {
        match steer(Arc::clone(&daemon), session.clone(), text.clone()).await {
            Err(error) if refused_as(&error, ErrorCode::NotSteerable) => {
                prompt(daemon, session, text).await
            }
            steered => steered,
        }
    } else {
        match prompt(Arc::clone(&daemon), session.clone(), text.clone()).await {
            Err(error) if refused_as(&error, ErrorCode::SessionBusy) => {
                steer(daemon, session, text).await
            }
            prompted => prompted,
        }
    }
}

/// Starts a turn of `session` on `text`, as the person at this TUI.
pub(super) async fn prompt(
    daemon: Arc<Daemon>,
    session: SessionId,
    text: String,
) -> Result<(), DaemonError> {
    let params = SessionPromptParams {
        session,
        content: vec![ContentBlock::Text { text }],
        timeout_ms: None,
        environment: ClientEnvironment::of_this_process(),
        idempotency_key: None,
        grant: None,
        author: PromptAuthor::Person,
    };
    daemon.request::<SessionPrompt>(&params).await.map(|_| ())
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
        crate::paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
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
    let opened = daemon.request::<SessionNew>(params).await?;
    // Nothing runs in a checkout the person kept it out of.
    crate::worktree::require(params.worktree, opened.worktree.as_ref())?;
    Ok(opened.session)
}
