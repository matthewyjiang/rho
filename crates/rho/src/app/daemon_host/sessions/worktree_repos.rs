//! The worktree a session opens in: one of the repository its workspace is
//! in, or, for a workspace in none, a folder with one of each of those it
//! holds that its client names, or of the one it holds when none is named (see
//! `crate::worktree::add_repos`). A workspace that holds several needs them
//! named, since a worktree of each of 30 repositories is gigabytes and rarely
//! what was meant.
//!
//! The refusals reach a client and an agent alike, whose ways to name the
//! repositories differ, so they name no field.
//!
//! A session that then fails to open takes it with it ([`undo`]).

use std::path::{Path, PathBuf};

use rho_protocol::{ErrorCode, RpcError, SessionId, SessionWorktree};
use rho_sdk::CancellationToken;

use super::{
    errors::{stopping as stopping_error, worktree_failed},
    open::Workspace,
    worktree_used::why_kept,
    Sessions,
};
use crate::{
    app::{
        daemon_host::{
            jobs::JobId,
            machine_git::{Found, SEARCH_LIMIT},
        },
        machines_cli::shown_folder,
        pull_requests::checkout::CutShort,
    },
    control_chars::{escape_controls, LineBreaks},
    paths::home_dir,
    worktree::{Allowed, Kind, Made, NeedsPrograms, Opening, Start, Started, WorktreeError},
};

/// A worktree added for a session, and the workspace in it the session
/// opens in.
pub(super) struct ForSession {
    pub(super) workspace: Workspace,
    pub(super) made: Made,
    /// Keeps it from being deleted until the session's job names it.
    pub(super) opening: Opening,
}

/// Why no new session opened.
#[derive(Debug)]
pub(super) enum NotOpened {
    /// Its worktree needs programs that nobody allowed.
    NeedsPrograms(Box<NeedsPrograms>),
    Refused(RpcError),
}

impl From<RpcError> for NotOpened {
    fn from(error: RpcError) -> Self {
        Self::Refused(error)
    }
}

impl From<NotOpened> for RpcError {
    fn from(why: NotOpened) -> Self {
        match why {
            NotOpened::NeedsPrograms(needs) => not_added_for(&WorktreeError::NeedsPrograms(needs)),
            NotOpened::Refused(error) => error,
        }
    }
}

/// Where whoever reads why no session opened is.
pub(super) enum ReadOn {
    /// On this machine.
    Here,
    /// On one linked with it, which calls this one so.
    Linked { this: String },
}

/// Why a session that `needs` programs doesn't open, for a person, or for the
/// session on a linked machine that asked for it. What git said stays in the
/// log, as does a command that would not read as it is.
pub(super) fn needs_programs(needs: &NeedsPrograms, read_on: &ReadOn) -> String {
    let escaped = |text: &str| escape_controls(text, LineBreaks::Escape);
    let folder = escaped(&shown_folder(&needs.repository, home_dir().as_deref()));
    let (on, never) = match read_on {
        ReadOn::Here => (
            String::new(),
            ", and Rho doesn't start that by itself".to_owned(),
        ),
        ReadOn::Linked { this } => (
            format!(" on {this}"),
            format!(
                ". {this} doesn't start that by itself for work from another machine, in Bypass \
                 either"
            ),
        ),
    };
    let hooks = match needs.has_hook {
        true => ", which also runs its hooks",
        false => "",
    };
    let instead = match needs.by_hand() {
        Some(command) => format!(
            "To have it done there, run `{command}`{on} yourself{hooks}, and open a session in \
             the new folder."
        ),
        None => format!("The log{on} has the command to run instead."),
    };
    format!(
        "This can't start: checking out {folder}{on} runs {}, which only its own git settings \
         name{never}. {instead}",
        needs.programs
    )
}

/// Adds a worktree under `root` for a session asked to open in
/// `workspace`, from where `start` says: of the repository `workspace` is
/// in, or, for a workspace in none, as `found` found it, of the one
/// repository it holds or of those `named` names (see
/// [`crate::worktree::add_repos`], which takes `stopping`).
pub(super) async fn add_for_session(
    root: &Path,
    workspace: &Workspace,
    found: &Found,
    named: &[String],
    start: Start,
    allowed: Allowed,
    stopping: &CancellationToken,
) -> Result<ForSession, NotOpened> {
    let asked = workspace.path();
    let held = held(asked, found);
    let repos = match (&held, named) {
        (Some((held, cut_short)), named)
            if !held.is_empty() || (*cut_short && !named.is_empty()) =>
        {
            chosen(asked, held, *cut_short, named)?
        }
        (_, []) => Vec::new(),
        (_, _) => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} is in a repository, or holds none, so none can be named to add a \
                     worktree of; ask for a worktree without naming any",
                    asked.display()
                ),
            )
            .into());
        }
    };
    let (worktree, kind, starts, cwd, started, opening) = if repos.is_empty() {
        let added = crate::worktree::add_until(root, asked, start, allowed, stopping).await;
        let added = match added {
            // A search cut short that found none can't say whether the
            // folder is in a repository or holds some. Git said it is in none.
            Err(WorktreeError::NotARepository(_)) if matches!(held, Some((_, true))) => {
                return Err(cut_short_unnamed(asked).into());
            }
            added => added.map_err(not_added)?,
        };
        let started = vec![(added.worktree.path.clone(), added.started)];
        (
            added.worktree,
            Kind::Single,
            vec![added.start],
            added.cwd,
            started,
            added.opening,
        )
    } else {
        let added = crate::worktree::add_repos(root, asked, &repos, start, allowed, stopping);
        let added = added.await.map_err(not_added)?;
        let folder = added.worktree.path.clone();
        let each = added.repos.into_iter();
        let (started, starts) = each
            .map(|repo| ((folder.join(repo.folder), repo.started), repo.start))
            .unzip();
        (
            added.worktree,
            Kind::Folder(repos),
            starts,
            folder.clone(),
            started,
            added.opening,
        )
    };
    for (path, started) in &started {
        log_started(&worktree.branch, &path.display().to_string(), started);
    }
    let made = Made {
        worktree,
        kind,
        starts,
    };
    match Workspace::parse("cwd", &cwd) {
        Ok(workspace) => Ok(ForSession {
            workspace,
            made,
            opening,
        }),
        Err(error) => Err(undo(error, Some(&made)).await.into()),
    }
}

/// The refusal of a session whose worktree could not be added.
fn not_added(error: WorktreeError) -> NotOpened {
    match error {
        WorktreeError::NeedsPrograms(needs) => NotOpened::NeedsPrograms(needs),
        WorktreeError::SameRepository { .. } => {
            RpcError::new(ErrorCode::InvalidParams, error.to_string()).into()
        }
        error => not_added_for(&error).into(),
    }
}

fn not_added_for(error: &WorktreeError) -> RpcError {
    worktree_failed(
        error,
        format!("could not open session in a worktree: {error}"),
    )
}

fn log_started(branch: &str, path: &str, started: &Started) {
    match started {
        Started::FellBack(_) => {
            tracing::warn!(%branch, %path, from = %started, "added a session worktree");
        }
        Started::Head | Started::Remote(_) => {
            tracing::info!(%branch, %path, from = %started, "added a session worktree");
        }
    }
}

/// `error`, of a session that failed to open, once what was `made` for it,
/// where nothing worked yet, is gone again. It names what could not go.
/// Call before the [`ForSession::opening`] drops.
pub(super) async fn undo(mut error: RpcError, made: Option<&Made>) -> RpcError {
    let Some(made) = made else {
        return error;
    };
    if let Err(left) = made.discard().await {
        let (path, branch) = (made.worktree.path.display(), &made.worktree.branch);
        tracing::warn!(%path, %branch, error = %left, "could not remove the worktree of a session that failed to open");
        error.message = format!(
            "{}; what was added for it at {path} on branch {branch} could not all be removed: {left}",
            error.message
        );
    }
    error
}

impl Sessions {
    /// [`add_for_session`] in this daemon, until it stops.
    pub(super) async fn add_worktree(
        &self,
        workspace: Workspace,
        found: Found,
        named: Vec<String>,
        start: Start,
        allowed: Allowed,
    ) -> Result<ForSession, NotOpened> {
        let (root, stopping) = (self.worktrees.root.clone(), self.stopping.clone());
        let (answer, asker) = tokio::sync::oneshot::channel();
        let adding = async move {
            let added =
                add_for_session(&root, &workspace, &found, &named, start, allowed, &stopping).await;
            // Whoever asked was dropped meanwhile, so nobody would undo it. One
            // dropped after this leaves it to the daily cleanup.
            if let Err(Ok(ForSession { made, opening, .. })) = answer.send(added) {
                undo(stopping_error(), Some(&made)).await;
                drop(opening);
            }
        };
        self.worktrees.adds.run(adding).await;
        asker.await.unwrap_or_else(|_| Err(stopping_error().into()))
    }

    /// Undoes the open of `opened`, a session refused with `error` once it
    /// had opened, whose job is `job`: deletes it, then does as [`undo`].
    /// Its worktree stays, and the error says so, when the session could not
    /// be deleted, or when another opened or worked in it since. Call once
    /// its [`ForSession::opening`] dropped.
    pub(super) async fn undo_opened(
        &self,
        mut error: RpcError,
        opened: &SessionId,
        job: &JobId,
        made: Option<&Made>,
    ) -> RpcError {
        let deleted = self.discard_opened(opened).await;
        let kept = match (deleted, made) {
            (false, _) => Some(format!("session {opened} could not be deleted again")),
            // One that opens or works there after this check, in a folder
            // shown for moments, loses it.
            (true, Some(made)) => self.keeps_opened(made).await.map(why_kept),
            (true, None) => None,
        };
        let Some(why) = kept else {
            let error = undo(error, made).await;
            // The delete kept it for the worktree.
            self.jobs.forget_without_worktree(job);
            return error;
        };
        let stays = made.map(|made| {
            let SessionWorktree { path, branch, .. } = &made.worktree;
            format!(", so {} on branch {branch} stays", path.display())
        });
        error.message = format!("{}; {why}{}", error.message, stays.unwrap_or_default());
        error
    }
}

/// The repositories of a workspace in no repository, as `found` found
/// them, by their folders relative to it, and whether the search was cut
/// short among the folders, so there may be more, or, with none found, the
/// workspace may be in a repository; `None` when it is in one, which git
/// then reads.
pub(super) fn held(workspace: &Path, found: &Found) -> Option<(Vec<PathBuf>, bool)> {
    match found {
        Found::InRepo => None,
        Found::Folder { repos, cut_short } => {
            let folders = repos.iter().map(|repo| repo.folder.clone()).collect();
            let walking = matches!(cut_short, Some(CutShort::Walking));
            Some((relative_to(workspace, folders), walking))
        }
    }
}

/// `held`, folders in `workspace`, relative to it.
fn relative_to(workspace: &Path, held: Vec<PathBuf>) -> Vec<PathBuf> {
    held.into_iter()
        .filter_map(|folder| Some(folder.strip_prefix(workspace).ok()?.to_path_buf()))
        .collect()
}

/// The refusal to add a worktree in `workspace` with no repository named,
/// whose search was cut short.
pub(super) fn cut_short_unnamed(workspace: &Path) -> RpcError {
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!("{}; name the ones to add a worktree of", cut(workspace)),
    )
}

fn cut(workspace: &Path) -> String {
    format!(
        "could not open session in a worktree: the search for the repositories {} \
         holds stopped at its {}-second limit",
        workspace.display(),
        SEARCH_LIMIT.as_secs()
    )
}

/// The repositories of `held`, those `workspace` holds, that a session's
/// worktree is added of: those `named` names with `/` between their parts,
/// each once, in the order named, or the one it holds when it names none.
/// Holding several and naming none is refused, with their names. After a
/// search `cut_short`, those named are taken when it found each, but none
/// named can't say there is only one.
pub(super) fn chosen(
    workspace: &Path,
    held: &[PathBuf],
    cut_short: bool,
    named: &[String],
) -> Result<Vec<PathBuf>, RpcError> {
    let name = |folder: &Path| {
        folder
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    };
    let names = || {
        let mut names: Vec<String> = held.iter().map(|folder| name(folder)).collect();
        names.sort();
        names.join(", ")
    };
    if named.is_empty() {
        if cut_short {
            return Err(cut_short_unnamed(workspace));
        }
        if let [one] = held {
            return Ok(vec![one.clone()]);
        }
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "{} holds {} repositories: {}; name the ones to add a worktree of",
                workspace.display(),
                held.len(),
                names()
            ),
        ));
    }
    let mut repos: Vec<PathBuf> = Vec::with_capacity(named.len());
    for asked in named {
        let Some(folder) = held.iter().find(|folder| name(folder) == *asked) else {
            if cut_short {
                return Err(RpcError::new(
                    ErrorCode::SessionOpenFailed,
                    format!("{} before it found one at `{asked}`", cut(workspace)),
                ));
            }
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "{} holds no repository at `{asked}`; it holds {}",
                    workspace.display(),
                    names()
                ),
            ));
        };
        if !repos.contains(folder) {
            repos.push(folder.clone());
        }
    }
    Ok(repos)
}

#[cfg(test)]
#[path = "worktree_repos_tests.rs"]
mod tests;
