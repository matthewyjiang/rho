//! A daemon's catalog of saved sessions, as the core reads it, on this
//! machine or a linked one: where a session no job writes works, and the
//! titles of sessions the daemon does not have loaded, which its job list
//! carries none for.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use rho_protocol::{
    methods::SessionList, ClientError, SessionId, SessionListParams, SessionSummary,
};

use super::{router::Reached, ControlError};
use rho_daemon_link::daemon_client::DaemonError;
use rho_sessions::session::catalog;

/// The catalog page a walk asks for: the daemon's largest
/// (`rho/session/list` refuses more than 1000).
const PAGE: u32 = 1000;

/// Walks the sessions saved in workspace `cwd`, or in every workspace
/// without one, newest first, until `visit` answers with a value; `None`
/// when it never did. Each page is one request, for which the daemon reads
/// its index of those sessions again.
async fn scan<T>(
    daemon: &Reached<'_>,
    cwd: Option<&Path>,
    mut visit: impl FnMut(SessionSummary) -> Option<T>,
) -> Result<Option<T>, ControlError> {
    let mut cursor = None;
    loop {
        let page = daemon
            .read::<SessionList>(&SessionListParams {
                cwd: cwd.map(Path::to_path_buf),
                cursor,
                limit: std::num::NonZeroU32::new(PAGE),
            })
            .await?;
        if let Some(found) = page.sessions.into_iter().find_map(&mut visit) {
            return Ok(Some(found));
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(None),
        }
    }
}

/// The title and workspace of saved session `session`; `None` when the catalog
/// lists none of that id. On this machine by the session's own row, or its
/// file: a list has neither one whose row was never written.
pub(super) async fn find(
    daemon: &Reached<'_>,
    session: &SessionId,
) -> Result<Option<(Option<String>, PathBuf)>, ControlError> {
    if let Reached::Local(_) = daemon {
        let id = session.as_str().to_owned();
        let found = tokio::task::spawn_blocking(move || anyhow::Ok(catalog::find(&id)?)).await;
        match found.map_err(anyhow::Error::from).flatten() {
            Ok(Some(saved)) => return Ok(Some((saved.title, saved.cwd))),
            // Only the daemon knows whose worktree it removed and adds back.
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::session_control::catalog", %error, %session, "could not look a session up")
            }
        }
    }
    scan(daemon, /*cwd*/ None, |saved| {
        (&saved.session == session).then_some((saved.title, saved.cwd))
    })
    .await
}

/// The saved titles of the `wanted` sessions that have one, each named
/// with the workspace it is saved in, so a title never comes from another
/// workspace's session of the same id. Those it could not read are left out,
/// and logged. On this machine it reads their rows. A linked one it asks for
/// each workspace's catalog, where a session the catalog does not list, as one
/// with nothing saved is not, costs a walk of its own workspace's sessions.
//
// One request a workspace, unless one holds over `PAGE` sessions. Measured
// on a workstation's store of 505 sessions in 55 workspaces: `rho sessions
// list --json`, which reads the same index in its own process, lists a
// workspace's 51 sessions in under 10 ms, and all 505 in 40 ms.
pub(super) async fn titles<'a>(
    daemon: &Reached<'_>,
    wanted: impl IntoIterator<Item = (&'a SessionId, &'a Path)>,
) -> HashMap<SessionId, String> {
    if let Reached::Local(_) = daemon {
        let wanted: Vec<_> = wanted
            .into_iter()
            .map(|(session, cwd)| (session.clone(), cwd.to_path_buf()))
            .collect();
        let read = move || {
            let titled = wanted.into_iter().filter_map(|(session, cwd)| {
                let title = catalog::title(&cwd, session.as_str()).unwrap_or_else(|error| {
                    tracing::warn!(target: "rho_coding_agent::app::session_control::catalog", %error, %session, "could not read a session's title");
                    None
                });
                Some((session, title?))
            });
            titled.collect()
        };
        return tokio::task::spawn_blocking(read).await.unwrap_or_default();
    }
    let mut workspaces: HashMap<&Path, HashSet<&SessionId>> = HashMap::new();
    for (session, workspace) in wanted {
        workspaces.entry(workspace).or_default().insert(session);
    }
    let mut titles = HashMap::new();
    for (workspace, mut wanted) in workspaces {
        let scanned = scan(daemon, Some(workspace), |saved| {
            if wanted.remove(&saved.session) {
                if let Some(title) = saved.title {
                    titles.insert(saved.session, title);
                }
            }
            wanted.is_empty().then_some(())
        })
        .await;
        if let Err(error) = scanned {
            tracing::warn!(target: "rho_coding_agent::app::session_control::catalog", %error, workspace = %workspace.display(), "could not read the titles saved in a workspace");
            // The daemon answered of this one alone, as for a folder on a
            // disk that doesn't: the others keep theirs. Any other error
            // would hold up each of them as long.
            let of_this_one = matches!(
                error,
                ControlError::Daemon(DaemonError::Request(ClientError::Rpc { .. }))
            );
            if !of_this_one {
                break;
            }
        }
    }
    titles
}
