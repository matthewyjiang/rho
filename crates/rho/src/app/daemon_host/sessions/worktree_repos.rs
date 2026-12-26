//! The worktree a session opens in: one of the repository its workspace is
//! in, or a folder with one of each of several (see
//! `crate::worktree::add_repos`): the one the workspace is in and those its
//! client names by their absolute paths, or, for a workspace in none, those
//! named so or by their folders in it, or the one it holds when none is
//! named. A workspace that holds several needs them named, since a worktree
//! of each of 30 repositories is gigabytes and rarely what was meant.
//!
//! Which ones is settled first ([`choose`]), with every refusal of a
//! request, then they are added ([`add`]).
//!
//! The refusals reach a client and an agent alike, whose ways to name the
//! repositories differ, so they name no field.
//!
//! A session that then fails to open takes it with it ([`undo`]).

use std::path::{Path, PathBuf};

use rho_protocol::{ErrorCode, RepositoryWorktree, RpcError, SessionId, SessionWorktree};
use rho_sdk::CancellationToken;

use super::{open::Workspace, reopen::parse_session, worktree_used::why_kept, Sessions};
use crate::{
    app::{
        daemon_host::{
            jobs::JobId,
            machine_git::{Found, SEARCH_LIMIT},
        },
        machines_cli::shown_folder,
        pull_requests::checkout::CutShort,
    },
    caller_context::Workspaces,
    control_chars::{escape_controls, LineBreaks},
    paths::home_dir,
    worktree::{
        own_of, toplevel, Allowed, Kind, Made, NeedsPrograms, Opening, Placed, Start, Started,
        WorktreeError,
    },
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

/// The repositories a session gets worktrees of.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Chosen {
    /// The one its workspace is in, alone.
    Own,
    /// Each of these, in one folder.
    Folder(Vec<Placed>),
}

impl Chosen {
    /// Whether a session asked to work in `workspace` works beside some of
    /// its worktrees, as in that of the repository `workspace` is in, rather
    /// than in the folder that holds them all.
    pub(super) fn leaves_some_beside(&self, workspace: &Path) -> bool {
        match self {
            Self::Own => false,
            Self::Folder(repos) => own_of(workspace, repos).is_some(),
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

/// The repositories a session asked to open in `workspace` gets worktrees of:
/// the one it is in, with those `named` names by path, or, for a workspace in
/// none, as `found` found it, those `named` names, or the one it holds.
/// Each named by path is held to the folders `allowed`. Nothing is made yet.
pub(super) async fn choose(
    workspace: &Path,
    found: &Found,
    named: &[String],
    allowed: &Workspaces,
) -> Result<Chosen, RpcError> {
    let held = held(workspace, found);
    if named.is_empty() {
        return match held {
            Some((held, cut_short)) if !held.is_empty() => {
                Ok(Chosen::Folder(vec![only(workspace, &held, cut_short)?]))
            }
            held => match toplevel(workspace).await {
                // A search cut short that found none can't say whether the
                // folder is in a repository or holds some. Git said it is in
                // none.
                Err(WorktreeError::NotARepository(_)) if matches!(held, Some((_, true))) => {
                    Err(cut_short_unnamed(workspace))
                }
                top => top
                    .map(|_| Chosen::Own)
                    .map_err(|error| not_added_for(&error)),
            },
        };
    }
    let own = match &held {
        Some((held, _)) if !held.is_empty() => None,
        _ => match toplevel(workspace).await {
            Ok(top) if workspace.starts_with(&top) => Some(top),
            // Git's `core.worktree` can name any folder.
            Ok(top) => {
                return Err(refused(format!(
                    "git keeps the files of the repository at {} in {}, not there; start the \
                     session in that folder",
                    workspace.display(),
                    top.display()
                )))
            }
            Err(WorktreeError::NotARepository(_)) => None,
            Err(error) => return Err(not_added_for(&error)),
        },
    };
    let (held, cut_short) = held.unwrap_or_default();
    let mut repos: Vec<Placed> = own.iter().map(|own| by_name(own.clone())).collect();
    for asked in named {
        let path = Path::new(asked);
        let repo = if path.is_absolute() || crate::paths::names_another_computer(path) {
            let top = top_at(path).await?;
            if !allowed.allows(&top) {
                return Err(refused(format!(
                    "{} is outside the folders this session may work in; name a repository in one \
                     of them",
                    top.display()
                )));
            }
            by_name(top)
        } else if let Some(own) = &own {
            return Err(refused(format!(
                "{} is in the repository {}, which gets a worktree anyway; name another one by \
                 its absolute path, not as `{asked}`",
                workspace.display(),
                own.display()
            )));
        } else {
            held_at(workspace, &held, cut_short, asked)?
        };
        if !repos.iter().any(|one| one.repository == repo.repository) {
            repos.push(repo);
        }
    }
    if own.is_some() && repos.len() == 1 {
        return Ok(Chosen::Own);
    }
    refuse_overlap(&repos)?;
    Ok(Chosen::Folder(repos))
}

/// Adds, under `root`, the worktrees of `chosen` for a session asked to open
/// in `workspace`, from where `start` says (see
/// [`crate::worktree::add_repos`], which takes `stopping`).
pub(super) async fn add(
    root: &Path,
    workspace: &Workspace,
    chosen: Chosen,
    start: Start,
    allowed: Allowed,
    stopping: &CancellationToken,
) -> Result<ForSession, NotOpened> {
    let asked = workspace.path();
    let (worktree, kind, cwd, started, opening) = match chosen {
        Chosen::Own => {
            let added = crate::worktree::add(root, asked, start, allowed);
            let added = added.await.map_err(not_added)?;
            let started = vec![(added.worktree.path.clone(), added.started)];
            (
                added.worktree,
                Kind::Single,
                added.cwd,
                started,
                added.opening,
            )
        }
        Chosen::Folder(repos) => {
            let added = crate::worktree::add_repos(root, asked, &repos, start, allowed, stopping);
            let added = added.await.map_err(not_added)?;
            let each = repos
                .iter()
                .map(|repo| added.worktree.path.join(&repo.place));
            let started = each.zip(added.started).collect();
            (
                added.worktree,
                Kind::Folder(repos),
                added.cwd,
                started,
                added.opening,
            )
        }
    };
    for (path, started) in &started {
        log_started(&worktree.branch, &path.display().to_string(), started);
    }
    let made = Made { worktree, kind };
    match Workspace::parse("cwd", &cwd) {
        Ok(workspace) => Ok(ForSession {
            workspace,
            made,
            opening,
        }),
        Err(error) => Err(undo(error, Some(&made)).await.into()),
    }
}

impl ForSession {
    /// The directories to add to the session, whose client asked for `asked`:
    /// the worktrees beside the one it works in, and those of `asked`, one in
    /// a repository that got a worktree at its place in that instead, unless
    /// it isn't there, so no session gets at the original by it.
    pub(super) fn added_dirs(&self, asked: Vec<PathBuf>) -> Vec<PathBuf> {
        let Kind::Folder(repos) = &self.made.kind else {
            return asked;
        };
        let (cwd, folder) = (self.workspace.path(), &self.made.worktree.path);
        let moved = asked.into_iter().filter_map(|dir| {
            // One that isn't there fails the open, as without worktrees.
            let Ok(at) = crate::paths::canonicalize(&dir) else {
                return Some(dir);
            };
            let Some(repo) = own_of(&at, repos) else {
                return Some(dir);
            };
            let inside = at.strip_prefix(&repo.repository).unwrap_or(&at);
            let moved = folder.join(&repo.place).join(inside);
            moved.is_dir().then_some(moved)
        });
        let beside = repos.iter().map(|repo| folder.join(&repo.place));
        moved
            .chain(beside.filter(|path| !cwd.starts_with(path)))
            .collect()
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
    RpcError::new(
        ErrorCode::SessionOpenFailed,
        format!("could not open session in a worktree: {error}"),
    )
}

fn refused(message: String) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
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
    /// Each worktree added for `session`, whose job says so; none, logged,
    /// when git can't say of what repository one is.
    pub(in crate::app::daemon_host) async fn worktrees_added_for(
        &self,
        session: &rho_protocol::SessionId,
    ) -> Vec<RepositoryWorktree> {
        let job = parse_session(session).ok();
        let job = job.and_then(|session| self.job_writing(&session));
        let made = job.and_then(|job| self.jobs.get(&job)?.made_worktree());
        let Some(made) = made else {
            return Vec::new();
        };
        made.each().await.unwrap_or_else(|error| {
            tracing::warn!(%session, %error, "could not say which repository a session's worktree is of");
            Vec::new()
        })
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

/// The one repository of `held`, those `workspace` holds. Holding several is
/// refused, with their names; after a search `cut_short`, one can't say there
/// is only one.
fn only(workspace: &Path, held: &[PathBuf], cut_short: bool) -> Result<Placed, RpcError> {
    match held {
        _ if cut_short => Err(cut_short_unnamed(workspace)),
        [one] => Ok(placed_in(workspace, one)),
        _ => Err(refused(format!(
            "{} holds {} repositories: {}; name the ones to add a worktree of",
            workspace.display(),
            held.len(),
            names(held)
        ))),
    }
}

/// The repository of `held`, those `workspace` holds, that is `asked`, its
/// folder with `/` between the parts. After a search `cut_short`, one it did
/// not find may be there.
fn held_at(
    workspace: &Path,
    held: &[PathBuf],
    cut_short: bool,
    asked: &str,
) -> Result<Placed, RpcError> {
    if let Some(folder) = held.iter().find(|folder| name(folder) == asked) {
        return Ok(placed_in(workspace, folder));
    }
    if cut_short {
        return Err(RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!("{} before it found one at `{asked}`", cut(workspace)),
        ));
    }
    let lacks = match held.is_empty() {
        true => "no repositories".to_owned(),
        false => format!("no repository at `{asked}`, only {}", names(held)),
    };
    Err(refused(format!(
        "{} holds {lacks}; name one elsewhere by its absolute path",
        workspace.display()
    )))
}

/// `folder`, relative to its workspace, as people and agents name it.
fn name(folder: &Path) -> String {
    let parts = folder.components();
    let parts: Vec<_> = parts
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

fn names(held: &[PathBuf]) -> String {
    let mut names: Vec<String> = held.iter().map(|folder| name(folder)).collect();
    names.sort();
    names.join(", ")
}

/// The repository at `folder` in `workspace`, at the same place in the folder
/// of worktrees.
fn placed_in(workspace: &Path, folder: &Path) -> Placed {
    Placed {
        repository: workspace.join(folder),
        place: folder.to_owned(),
    }
}

/// `repository`, under its own name in the folder of worktrees.
fn by_name(repository: PathBuf) -> Placed {
    let place = repository.file_name().unwrap_or("repository".as_ref());
    Placed {
        place: place.into(),
        repository,
    }
}

/// The folder `path` names from the root to add a worktree of, links resolved.
/// A path to another computer is refused before anything reaches for it.
fn resolved_folder(path: &Path) -> Result<PathBuf, RpcError> {
    let shown = path.display();
    if crate::paths::names_another_computer(path) {
        return Err(refused(format!(
            "{shown} names another computer; name a repository on this one"
        )));
    }
    let at = crate::paths::canonicalize(path)
        .map_err(|error| refused(format!("could not find a repository at {shown}: {error}")))?;
    if !at.is_dir() {
        return Err(refused(format!(
            "{shown} is a file; name a repository's folder"
        )));
    }
    Ok(at)
}

/// The top of the repository, or of the worktree of one, that `path` names
/// from the root.
async fn top_at(path: &Path) -> Result<PathBuf, RpcError> {
    let at = resolved_folder(path)?;
    let shown = path.display();
    match toplevel(&at).await {
        Ok(top) if top == at => Ok(top),
        Ok(top) => Err(refused(format!(
            "{shown} is inside the repository {}; name that",
            top.display()
        ))),
        Err(WorktreeError::NotARepository(_)) => Err(refused(format!(
            "{shown} is in no git repository; name a repository's folder"
        ))),
        Err(error) => Err(refused(format!(
            "could not read the repository at {shown}: {error}"
        ))),
    }
}

/// Refuses `repos` when the worktrees of two would be at one place in their
/// folder, or one inside the other.
fn refuse_overlap(repos: &[Placed]) -> Result<(), RpcError> {
    // Where most disks take `Api` and `api` for one.
    let folds = cfg!(any(windows, target_os = "macos"));
    let place = |repo: &Placed| match folds {
        true => PathBuf::from(repo.place.to_string_lossy().to_lowercase()),
        false => repo.place.clone(),
    };
    let pairs = repos.iter().enumerate();
    let pairs = pairs.flat_map(|(ix, one)| repos[ix + 1..].iter().map(move |other| (one, other)));
    for (one, other) in pairs {
        let (a, b) = (place(one), place(other));
        let overlap = if a == b {
            "at one place"
        } else if a.starts_with(&b) || b.starts_with(&a) {
            "one inside the other"
        } else {
            continue;
        };
        return Err(refused(format!(
            "the worktrees of {} and {} would be {overlap}, `{}` and `{}`; name them for \
             separate sessions",
            one.repository.display(),
            other.repository.display(),
            name(&one.place),
            name(&other.place)
        )));
    }
    Ok(())
}

#[cfg(test)]
#[path = "worktree_repos_tests.rs"]
mod tests;
