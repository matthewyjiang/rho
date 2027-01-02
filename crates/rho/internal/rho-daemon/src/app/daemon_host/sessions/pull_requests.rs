//! A session's pull requests over the socket: clients list them for many
//! sessions at once ([`wire::SESSION_PULL_REQUEST_LIST`]), show one
//! ([`wire::SESSION_PULL_REQUEST_SHOW`]), and link or unlink one
//! ([`wire::SESSION_PULL_REQUEST_LINK`], [`wire::SESSION_PULL_REQUEST_UNLINK`]),
//! through the daemon's one pull request service (see `pull_request_wake`).
//!
//! The session need not be loaded: its workspace is the loaded session's,
//! else the saved one's. A `list` or `show` looks at what that workspace has
//! checked out (`FolderRepos::look`), asking git about
//! `checkout::RESOLVES_AT_ONCE` of them at a time, and asks the jobs whether
//! it is the worktree the daemon added for the session, whose branch's pull
//! request is then the session's own; it leases what it names, so the
//! service reads it while clients look. A workspace in no repository has the
//! repositories it holds instead, searched anew each time within the
//! search's limit. Pull request text is resolved in that workspace by the
//! one resolver the agent's tools use (`PullRequestInbox::resolve`). Each
//! handler takes `now` from the daemon host, so tests run them at a fixed
//! time.
//!
//! A loaded session's clients follow its pull requests as
//! [`wire::SessionEvent::PullRequests`]: one reporter tells every loaded
//! session's feed whenever the service says they may have changed, and
//! each request here tells the session's feed before it answers, so what a
//! client just read is what the feed last sent. The feed sends only a set
//! that differs from the last.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures_util::{future, stream, StreamExt as _};
use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::SessionId;

use super::{
    errors::stopping,
    reopen::{parse_session, saved_workspace},
    store::store_blocking,
    ConfigStore, Sessions,
};
use crate::app::daemon_host::machine_git::FolderRepos;
use rho_pull_requests::{
    ForgesConfig,
    {
        checkout::{Looked, Worktree, RESOLVES_AT_ONCE},
        ForgeRegistry, LinkOrigin, PullRequestError, PullRequests, ReadForges, ReadScripts,
        ShowRead, ShowTarget,
    },
};
use rho_sessions::session::Session as StoredSession;

/// The most sessions one `list` names.
//
// The same bound as a `rho/session/list` page (`catalog::MAX_PAGE_SIZE`), so
// a client leases every row of a page in one request. What a full request
// costs, none of it timed at this size: one blocking lookup in the session
// index for the sessions not loaded, which reconciles the index at most once
// when any is missing (its cost grows with the saved store, not with this
// limit); `git` twice for each session found, 8 at a time, at the 3 to 4 ms a
// command measured for `rho_git::git::GIT_DEADLINE`, about 1 s by arithmetic;
// and for the poller, 10 summary queries a host every 5 minutes
// (`gh_query::SUMMARIES_PER_QUERY`), which it logs. A tripwire: more is
// refused with this limit and the asked count. The protocol publishes it as
// the request schema's `maxItems`; this check serves clients that do not
// validate against the schema.
const LISTED_SESSIONS: usize = wire::SessionPullRequestListParams::MAX_SESSIONS;

/// Reads `[forges]` through `settings`, which reads `config.toml` again
/// once it changed and keeps the last that loaded.
pub(super) fn read_forges(settings: &Arc<ConfigStore>) -> ReadForges {
    let settings = Arc::clone(settings);
    Box::new(move || {
        let settings = Arc::clone(&settings);
        Box::pin(async move {
            let config = settings.agent_config().await;
            // None has loaded yet, so there are no entries to keep.
            config.map_or_else(|_| ForgesConfig::default(), |config| config.forges.clone())
        })
    })
}

/// Reads the Git host scripts that are on, so turning one on or off counts
/// at once.
pub(in crate::app::daemon_host) fn read_scripts(rho_home: &Path) -> ReadScripts {
    let home = rho_home.to_owned();
    Box::new(move || {
        let home = home.clone();
        Box::pin(async move {
            let read = move || rho_sessions::extensions::host_scripts(&home);
            let scripts = tokio::task::spawn_blocking(read).await;
            scripts
                .map_err(anyhow::Error::from)
                .flatten()
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not read the Git host extensions");
                    Vec::new()
                })
        })
    })
}

impl Sessions {
    /// The searches of the folders the daemon's sessions are in for the
    /// repositories they hold.
    pub(in crate::app::daemon_host) fn folder_repos(&self) -> &Arc<FolderRepos> {
        self.pull_requests.folder_repos()
    }

    /// The daemon's one pull request service.
    pub(in crate::app::daemon_host) fn pull_request_service(&self) -> &PullRequests {
        self.pull_requests.service()
    }

    /// Which forge serves a host.
    pub(in crate::app::daemon_host) fn forges(&self) -> &Arc<ForgeRegistry> {
        self.pull_requests.service().forges()
    }

    /// `rho/session/pull_request/list` at `now` (unix milliseconds): each
    /// session asked that is loaded or saved, in the order asked, leased
    /// for the listed cadence. An id that is malformed, or whose lookup
    /// failed, is left out and logged, as one nothing is saved under is.
    /// Refused once the daemon stops: the lookups only read, and hundreds of
    /// them would hold up its stop.
    pub(in crate::app::daemon_host) async fn pull_request_list(
        &self,
        params: wire::SessionPullRequestListParams,
        now: u64,
    ) -> Result<wire::SessionPullRequestListResponse, RpcError> {
        let asked = params.sessions.len();
        if asked > LISTED_SESSIONS {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{asked} sessions is over the pull request list's limit (LISTED_SESSIONS = {LISTED_SESSIONS})"
                ),
            ));
        }
        let named: Vec<(wire::SessionId, SessionId)> = params
            .sessions
            .into_iter()
            .filter_map(|named| match parse_session(&named) {
                Ok(id) => Some((named, id)),
                Err(_) => {
                    tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::pull_requests", session = %named, "left a malformed session id out of a pull request list");
                    None
                }
            })
            .collect();
        let Some(looks) = self.unless_stopping(self.look_at_listed(named)).await else {
            return Err(stopping());
        };
        let service = self.pull_requests.service();
        let sessions = looks
            .into_iter()
            .map(|((named, id), look)| {
                service.list(&id, look, now);
                wire::ListedSessionPullRequests::new(named, self.tell_pull_requests(&id, now))
            })
            .collect();
        Ok(wire::SessionPullRequestListResponse::new(sessions))
    }

    /// What the workspace of each of `named` that is loaded or saved has
    /// checked out. Only reads, so it may be dropped halfway.
    async fn look_at_listed(
        &self,
        named: Vec<(wire::SessionId, SessionId)>,
    ) -> Vec<((wire::SessionId, SessionId), Looked)> {
        let ids: Vec<SessionId> = named.iter().map(|(_, id)| id.clone()).collect();
        let workspaces = self.pull_request_workspaces(&ids).await;
        let worktrees = self.jobs.session_worktrees(&ids);
        let (found, workspaces): (Vec<_>, Vec<_>) = named
            .into_iter()
            .zip(workspaces.into_iter().zip(worktrees))
            .filter_map(|(named, (workspace, own))| {
                let workspace = workspace?;
                let worktree = worktree_of(&workspace, own.as_ref());
                Some((named, (workspace, worktree)))
            })
            .unzip();
        let forges = self.forges();
        // All at once, so sessions in one folder share its search and ones
        // on a dead disk wait its limit side by side; git then a few at a
        // time.
        let searches = workspaces
            .iter()
            .map(|(workspace, _)| self.folder_repos().look(forges, workspace));
        let looked = future::join_all(searches).await;
        let looks: Vec<Looked> = stream::iter(looked.into_iter().zip(workspaces))
            .map(|(looked, (workspace, worktree))| async move {
                looked.checkout(forges, &workspace, worktree).await
            })
            .buffered(RESOLVES_AT_ONCE)
            .collect()
            .await;
        found.into_iter().zip(looks).collect()
    }

    /// `rho/session/pull_request/show` at `now` (unix milliseconds): the
    /// session's pull requests and the target's detail, leased for the
    /// shown cadence. A linked target's text is resolved as a link's is.
    pub(in crate::app::daemon_host) async fn pull_request_show(
        &self,
        params: wire::SessionPullRequestShowParams,
        now: u64,
    ) -> Result<wire::SessionPullRequestShowResponse, RpcError> {
        let id = parse_session(&params.session)?;
        let read = match params.read {
            wire::PullRequestRead::Cached => ShowRead::Cached,
            wire::PullRequestRead::Fresh => ShowRead::Fresh,
            // Unreachable: the enum has no `Unknown`, so decoding the
            // params refuses a value this daemon does not know.
            _ => return Err(not_known("read")),
        };
        let workspace = self.required_workspace(&id).await?;
        let service = self.pull_requests.service();
        let target = match &params.target {
            wire::PullRequestTarget::Branch => ShowTarget::Branch,
            wire::PullRequestTarget::Linked { pull_request } => ShowTarget::Linked(
                self.pull_requests
                    .inbox(&id, &workspace)
                    .resolve(pull_request)
                    .await
                    .map_err(refusal)?
                    .pr,
            ),
            wire::PullRequestTarget::Repo { folder } => {
                ShowTarget::Repo(PathBuf::from(folder.as_str()))
            }
            // Unreachable, as for `read` above.
            _ => return Err(not_known("target")),
        };
        let own = self
            .jobs
            .session_worktrees(std::slice::from_ref(&id))
            .pop()
            .flatten();
        let worktree = worktree_of(&workspace, own.as_ref());
        let look = self
            .folder_repos()
            .look(service.forges(), &workspace)
            .await
            .checkout(service.forges(), &workspace, worktree)
            .await;
        let detail = service
            .show(&id, look, target, read, now)
            .await
            .map_err(refusal)?;
        Ok(wire::SessionPullRequestShowResponse::new(
            self.tell_pull_requests(&id, now),
            detail
                .as_ref()
                .map(|detail| Box::new(wire::PullRequestDetail::from(detail))),
        ))
    }

    /// `rho/session/pull_request/link` at `now` (unix milliseconds), as the
    /// person using the client.
    pub(in crate::app::daemon_host) async fn pull_request_link(
        &self,
        params: wire::SessionPullRequestLinkParams,
        now: u64,
    ) -> Result<wire::SessionPullRequestLinkResponse, RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&params.session)?;
        let workspace = self.required_workspace(&id).await?;
        let inbox = self.pull_requests.inbox(&id, &workspace);
        // May wait minutes for a forge adapter, so before the lock, which
        // opening, forking and deleting the session wait for.
        let named = inbox.resolve(&params.pull_request).await;
        let named = named.map_err(refusal)?;
        // Held from the second lookup through the save, as a delete holds it
        // until the session's files are gone: a link never saves a record
        // for a session deleted meanwhile.
        let _reopening = self.reopening.lock(&id).await;
        self.required_workspace(&id).await?;
        let linked = inbox
            .link_named(named, LinkOrigin::User, now)
            .map_err(refusal)?;
        Ok(wire::SessionPullRequestLinkResponse::new(
            wire::PullRequestId::from(&linked.pr),
            self.tell_pull_requests(&id, now),
        ))
    }

    /// `rho/session/pull_request/unlink` at `now` (unix milliseconds),
    /// which ends a watch on it too.
    pub(in crate::app::daemon_host) async fn pull_request_unlink(
        &self,
        params: wire::SessionPullRequestUnlinkParams,
        now: u64,
    ) -> Result<wire::SessionPullRequestUnlinkResponse, RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&params.session)?;
        let workspace = self.required_workspace(&id).await?;
        let inbox = self.pull_requests.inbox(&id, &workspace);
        let named = inbox.resolve(&params.pull_request).await;
        let named = named.map_err(refusal)?;
        // After the adapter, as for a link.
        let _reopening = self.reopening.lock(&id).await;
        self.required_workspace(&id).await?;
        inbox.unlink_named(named).map_err(refusal)?;
        Ok(wire::SessionPullRequestUnlinkResponse::new(
            self.tell_pull_requests(&id, now),
        ))
    }

    /// Tells each loaded session's clients its pull requests whenever they
    /// may have changed, as of `clock` (unix milliseconds), until the
    /// daemon starts stopping. A session loaded since the last change is
    /// told at the next. A merge may finish a session that is not loaded too,
    /// which only those who list the sessions show.
    pub(super) async fn report_pull_requests(&self, clock: impl Fn() -> u64) {
        let service = self.pull_requests.service();
        let mut stood = service.standings();
        loop {
            // Before the reads, so a change during them wakes the next pass.
            let changed = service.changes();
            // Copied out, so the daemon-wide map is not held under a feed.
            let loaded = self.loaded().clone();
            for (id, session) in &loaded {
                session
                    .feed
                    .update_pull_requests(|| service.view(id, clock()));
            }
            let stand = service.standings();
            let ids: HashSet<_> = stood.keys().chain(stand.keys()).collect();
            let (here, elsewhere): (Vec<_>, Vec<_>) = ids
                .into_iter()
                .filter(|id| stood.get(*id) != stand.get(*id))
                .partition(|id| loaded.contains_key(*id));
            for id in here {
                self.jobs.work_moved(&loaded[id].job);
            }
            if !elsewhere.is_empty() {
                self.tell_lists_changed();
            }
            stood = stand;
            tokio::select! {
                () = self.stopping.cancelled() => return,
                () = changed => {}
            }
        }
    }

    /// Session `id`'s pull requests at `now` (unix milliseconds). A loaded
    /// session's clients are told them first, if they changed.
    fn tell_pull_requests(&self, id: &SessionId, now: u64) -> wire::SessionPullRequests {
        let read = || self.pull_requests.service().view(id, now);
        let loaded = self.loaded().get(id).cloned();
        match loaded {
            Some(session) => session.feed.update_pull_requests(read),
            None => read(),
        }
    }

    /// The workspace of session `id`: the loaded session's, else the saved
    /// one's; `SessionNotFound` when nothing is loaded or saved under it.
    pub(super) async fn required_workspace(&self, id: &SessionId) -> Result<PathBuf, RpcError> {
        let loaded = self
            .loaded()
            .get(id)
            .map(|session| session.workspace.clone());
        match loaded {
            Some(workspace) => Ok(workspace),
            None => saved_workspace(id).await,
        }
    }

    /// The workspace of each of `ids`, in order: the loaded session's, else
    /// the saved one's, every saved one looked up in one blocking hop that
    /// reconciles the session index at most once. `None` where nothing is
    /// loaded or saved, or where the lookup failed, which is logged.
    async fn pull_request_workspaces(&self, ids: &[SessionId]) -> Vec<Option<PathBuf>> {
        let mut workspaces: Vec<Option<PathBuf>> = {
            let loaded = self.loaded();
            ids.iter()
                .map(|id| loaded.get(id).map(|session| session.workspace.clone()))
                .collect()
        };
        let (slots, unloaded): (Vec<usize>, Vec<String>) = ids
            .iter()
            .enumerate()
            .filter(|(ix, _)| workspaces[*ix].is_none())
            .map(|(ix, id)| (ix, id.as_str().to_owned()))
            .unzip();
        if unloaded.is_empty() {
            return workspaces;
        }
        let rho_home = self.rho_home.clone();
        let saved = store_blocking(
            "look up the sessions a pull request list named",
            move || Ok(StoredSession::workspaces_of(&rho_home, &unloaded)),
        )
        .await;
        let saved = match saved {
            Ok(saved) => saved,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::pull_requests", %error, "left the saved sessions out of a pull request list");
                return workspaces;
            }
        };
        for (ix, saved) in slots.into_iter().zip(saved) {
            match saved {
                Ok(workspace) => workspaces[ix] = workspace,
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::pull_requests",
                        session = %ids[ix],
                        error = format!("{error:#}"),
                        "left a saved session out of a pull request list: its lookup failed"
                    )
                }
            }
        }
        workspaces
    }
}

/// Whose worktree `workspace` is, given the root of the worktree the
/// daemon added for its session and when, if it did.
pub(super) fn worktree_of(workspace: &Path, own: Option<&(PathBuf, u64)>) -> Worktree {
    match own {
        Some((root, added_at)) if workspace.starts_with(root) => Worktree::Own {
            added_at: *added_at,
        },
        Some(_) | None => Worktree::Shared,
    }
}

/// The refusal of a value of `what` this daemon does not know.
fn not_known(what: &str) -> RpcError {
    RpcError::new(
        ErrorCode::InvalidParams,
        format!("this daemon does not know that pull request {what}"),
    )
}

/// The error a request answers when the service refused it.
fn refusal(error: PullRequestError) -> RpcError {
    let code = match &error {
        PullRequestError::InvalidTarget(_) => ErrorCode::InvalidParams,
        PullRequestError::Store(_) => ErrorCode::InternalError,
        // Only a watch reads the forge before it answers, or counts
        // watches; a show keeps what it could not read as trouble. None is
        // of a channel.
        PullRequestError::AlreadyEnded { .. }
        | PullRequestError::NotInstalled(_)
        | PullRequestError::SignedOut { .. }
        | PullRequestError::NoForge(_)
        | PullRequestError::Budget { .. }
        | PullRequestError::TooManyWatches { .. }
        | PullRequestError::NotFound(_)
        | PullRequestError::Read(_)
        | PullRequestError::NotShared(_) => ErrorCode::InternalError,
    };
    RpcError::new(code, error.to_string())
}

#[cfg(test)]
#[path = "pull_requests_tests.rs"]
mod tests;
