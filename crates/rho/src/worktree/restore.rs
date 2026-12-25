//! Adding back a session's worktree that cleanup or a delete removed.

use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use rho_protocol::SessionWorktree;
use rho_sdk::CancellationToken;

use super::{
    adding::{Adding, ByHand, Hook, Target},
    answered,
    folder::{admin_named_by, in_git_dir},
    git_dir_of,
    programs::Allowed,
    settings::Without,
    succeeded, WorktreeError,
};

/// The file rho leaves in git's record of a worktree when a stop cut adding it
/// back short: git may have finished, but not the hook it ran.
const CUT_SHORT: &str = "rho-cut-short";

/// What [`restore`] checks out in the worktree it adds back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// Its branch, made again at the commit when someone deleted it.
    Branch,
    /// The commit alone, as when its branch is checked out elsewhere.
    Detached,
}

/// Adds `worktree` back where it was after cleanup or a delete removed it with
/// `commit` checked out, as `checkout` says, and makes `cwd`, the session's
/// directory in it, when git does not track it. When git no longer has
/// `commit`, as once a squash-merged branch is deleted and git collects
/// what only it held, it starts from the origin's `HEAD`, which [`super::merge_of`]
/// found has its changes while the origin stays on the branch it checked,
/// unless only the remote's default branch had them: then the worktree
/// comes back without them, and they stay on the remote.
///
/// Once `stopping` it fails as [`WorktreeError::Stopping`], and leaves what git
/// had made for the next reopen, which takes it away.
pub(crate) async fn restore(
    worktree: &SessionWorktree,
    commit: &str,
    cwd: &Path,
    checkout: Checkout,
    allowed: Allowed,
    stopping: &CancellationToken,
) -> Result<Hook, WorktreeError> {
    let origin = &worktree.origin;
    let add = add_back(
        origin,
        /*git_dir*/ None,
        &worktree.branch,
        commit,
        checkout,
    )
    .await?;
    let adding = Adding {
        dir: origin,
        git_dir: None,
        settings: Vec::new(),
        by_hand: ByHand::back(origin, &worktree.path, &add.target),
        path: &worktree.path,
        target: add.target,
        locked: None,
        stopping: Some(stopping),
    };
    let hook = match adding.add(allowed.in_checkout(origin).await).await {
        Err(stopped) if stopped.is_stop() => {
            mark_cut_short(&worktree.path);
            return Err(stopped);
        }
        added => added?,
    };
    std::fs::create_dir_all(cwd).map_err(|error| WorktreeError::Io {
        path: cwd.to_path_buf(),
        error,
    })?;
    Ok(hook)
}

/// Says of the worktree at `path`, if git had made one, that nobody added it by
/// hand.
fn mark_cut_short(path: &Path) {
    let Ok(Some(admin)) = admin_named_by(path) else {
        return;
    };
    if let Err(error) = std::fs::write(admin.join(CUT_SHORT), "") {
        tracing::warn!(path = %path.display(), %error, "could not note that adding a worktree back was cut short");
    }
}

/// Has git forget `worktree` when rho was cut short between the two steps of
/// adding it back ([`Adding::add`]): it then has no index. Git locks one while
/// it is at work there, as when the person adds it, so a locked one stays.
pub(crate) async fn forget_unstarted(worktree: &SessionWorktree) -> Result<(), WorktreeError> {
    let path = &worktree.path;
    let Ok(Some(admin)) = admin_named_by(path) else {
        return Ok(());
    };
    let nothing_else = std::fs::read_dir(path)
        .is_ok_and(|mut there| there.all(|one| one.is_ok_and(|one| one.file_name() == ".git")));
    if !nothing_else || admin.join("index").exists() || admin.join("locked").exists() {
        return Ok(());
    }
    let remove = ["worktree", "remove", "--force"].map(OsStr::new);
    let args = remove.into_iter().chain([path.as_os_str()]);
    succeeded(&worktree.origin, "worktree remove", args)
        .await
        .map(drop)
}

/// Whether a person added `worktree` back themselves, as
/// [`WorktreeError::NeedsPrograms`] tells them to: it is there whole, on its
/// branch, and its repository names programs that rho may not start. Also when
/// they are allowed by now, as without them rho can't tell that it is
/// unchanged.
pub(crate) async fn added_by_hand(worktree: &SessionWorktree) -> Result<bool, WorktreeError> {
    let (origin, path) = (&worktree.origin, &worktree.path);
    let Ok(Some(admin)) = admin_named_by(path) else {
        return Ok(false);
    };
    if admin.join(CUT_SHORT).exists() {
        return Ok(false);
    }
    // Git writes the index last.
    let whole = admin.join("index").is_file() && !admin.join("locked").exists();
    let on_branch = crate::git::read_small(&admin.join("HEAD"))
        .is_some_and(|head| head.trim_end() == format!("ref: refs/heads/{}", worktree.branch));
    if !whole || !on_branch || git_dir_of(path).await? != git_dir_of(origin).await? {
        return Ok(false);
    }
    match Without::read(path, &[]).await {
        Ok(without) => Ok(without.lacks_some()),
        Err(WorktreeError::SettingsUnread { .. }) => Ok(true),
        Err(error) => Err(error),
    }
}

/// How `git worktree add` adds a worktree back.
pub(super) struct AddBack {
    pub(super) target: Target,
    /// The commit it then has checked out.
    pub(super) commit: String,
}

/// How to add back a worktree of the repository at `origin` as [`restore`]
/// says. Git is told that the repository is `git_dir` when that is given,
/// and else finds it.
pub(super) async fn add_back(
    origin: &Path,
    git_dir: Option<&Path>,
    branch: &str,
    commit: &str,
    checkout: Checkout,
) -> Result<AddBack, WorktreeError> {
    let told = |args: &[&str]| match git_dir {
        Some(git_dir) => in_git_dir(git_dir, args),
        None => args.iter().map(OsString::from).collect(),
    };
    let commit_of = |name: &str| {
        let object = format!("{name}^{{commit}}");
        let verify = told(&["rev-parse", "--verify", "--quiet", &object]);
        answered(origin, "rev-parse", verify)
    };
    let commit = match commit_of(commit).await? {
        Some(commit) => commit,
        None => {
            let head = succeeded(origin, "rev-parse", told(&["rev-parse", "HEAD"])).await?;
            tracing::warn!(
                %branch,
                missing = %commit,
                %head,
                "git no longer has the commit a session worktree was removed at; \
                 adding it back at the origin's HEAD"
            );
            head
        }
    };
    Ok(match checkout {
        Checkout::Branch => match commit_of(&format!("refs/heads/{branch}")).await? {
            Some(tip) => AddBack {
                target: Target::Branch(branch.to_owned()),
                commit: tip,
            },
            // Deleted since, as merged branches often are.
            None => AddBack {
                target: Target::NewBranch {
                    name: branch.to_owned(),
                    start: commit.clone(),
                },
                commit,
            },
        },
        Checkout::Detached => AddBack {
            target: Target::Detached(commit.clone()),
            commit,
        },
    })
}
