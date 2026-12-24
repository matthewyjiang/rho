//! The repositories a folder in no repository holds, as when several are
//! checked out side by side under the one folder a session starts in: each
//! folder up to two below it with a `.git` of its own, as `<folder>/<repo>`
//! and `<folder>/src/<repo>`. Hidden folders and symlinks are passed over,
//! and a repository's own folders are not searched, so its submodules and
//! nested clones are not counted.
//!
//! Whether the folder is in a repository is read from the `.git` and the
//! `HEAD` of it and of each folder above it, never asked of git: git that
//! is slow or fails leaves a repository one, so one with submodules under
//! `src/` never reads as a folder of repositories, nor a bare repository's
//! folder as one in none.
//!
//! [`FolderRepos`] searches a folder each time a client lists or shows a
//! session in it, or asks `rho/git/repos` of it, and keeps nothing after:
//! a `git init`, a clone or a branch switched in a terminal shows on the
//! next one. Each repository's branch, `origin` and default branch are read
//! from its `.git` files ([`dot_git::Files::held`]), and by git only where
//! those could read otherwise. Only one on a branch other than its
//! `origin`'s default is followed, so a folder of clones on their default
//! branches looks up nothing.
//!
//! A search has [`SEARCH_LIMIT`], git included: what it found by then is
//! the answer, marked cut short. Its folders are read on a thread of its
//! own, which the daemon's stop never waits for, so a disk that stopped
//! answering under one session's folder holds up no other session and no
//! stop. Each folder has at most one search at a time: a look while one
//! runs waits on that one, so a folder that hangs costs one thread.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use rho_protocol::{
    methods::{FolderRepo, GitHead, HostPath},
    ClientEnvironment,
};
use tokio::sync::{mpsc, watch};

use super::dot_git;
use crate::{
    app::pull_requests::{
        checkout::{self, Checkout, HeldRepo},
        BranchId, ForgeRegistry,
    },
    git::is_missing,
};

/// The longest a look at a folder waits for its search, git included.
//
// Reading a folder of 30 clones from their files takes a few milliseconds;
// this is for a disk that stopped answering, or a git that hangs, so the
// list of every session waits no longer than this.
pub(in crate::app::daemon_host) const SEARCH_LIMIT: Duration = Duration::from_secs(2);

/// The most repositories a session follows, the most recently used; the
/// rest are counted as left out.
//
// What a sidebar can show under one session. Each followed repository is
// one branch lookup on its forge per period while a client lists the
// session.
pub(in crate::app::daemon_host) const MAX_REPOS: usize = 100;

/// The folders being searched, each by its one search under way; shared by
/// every session and `rho/git/repos`.
#[derive(Debug)]
pub(in crate::app::daemon_host) struct FolderRepos {
    searching: Arc<Mutex<HashMap<PathBuf, watch::Receiver<Progress>>>>,
    /// Reads a folder, on the search's own thread: [`walk`], or a test's.
    walk: fn(&Path, &Walking),
}

impl Default for FolderRepos {
    fn default() -> Self {
        Self {
            searching: Arc::default(),
            walk,
        }
    }
}

/// What one look at a folder found.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Found {
    /// It is in a repository, or its `.git` files can't say it is not:
    /// git says what it has checked out.
    InRepo,
    /// The search could not tell in time whether it is in a repository:
    /// git says, as for [`Self::InRepo`], and no repository then reads as
    /// a search cut short.
    Unknown,
    /// It is in none, and holds these repositories, most recently used
    /// first, if any.
    Folder {
        /// Each one's folder, absolute.
        repos: Vec<PathBuf>,
        /// Those on a branch other than their `origin`'s default, on a host
        /// the registry trusts, in the same order.
        followed: Vec<HeldRepo>,
        /// Whether the search was cut short at its limit, so there may be
        /// more of either.
        cut_short: bool,
    },
}

impl FolderRepos {
    /// What `folder` holds now, as its search found it within
    /// [`SEARCH_LIMIT`].
    pub(in crate::app::daemon_host) async fn look(
        &self,
        forges: &Arc<ForgeRegistry>,
        folder: &Path,
    ) -> Found {
        let mut progress = self.search(forges, folder);
        // A search that stopped without its end, as when the daemon stops,
        // reads as one cut short.
        let done = progress.wait_for(|progress| progress.done);
        let _ = tokio::time::timeout(SEARCH_LIMIT, done).await;
        let progress = progress.borrow();
        found(&progress)
    }

    /// The search of `folder` under way, started now if none is.
    fn search(&self, forges: &Arc<ForgeRegistry>, folder: &Path) -> watch::Receiver<Progress> {
        let mut searching = lock(&self.searching);
        // One whose task is gone, as when a runtime stopped, is not.
        if let Some(progress) = searching
            .get(folder)
            .filter(|progress| progress.has_changed().is_ok())
        {
            return progress.clone();
        }
        let (progress, receiver) = watch::channel(Progress::default());
        searching.insert(folder.to_path_buf(), receiver.clone());
        drop(searching);
        let (searching, forges) = (Arc::clone(&self.searching), Arc::clone(forges));
        let (at, walk) = (folder.to_path_buf(), self.walk);
        tokio::spawn(async move {
            let progress = Arc::new(progress);
            run(&forges, &at, walk, &progress).await;
            // Gone first, so a look from now on searches anew.
            lock(&searching).remove(&at);
            progress.send_modify(|progress| progress.done = true);
        });
        receiver
    }

    /// One that reads folders with `walk`.
    #[cfg(test)]
    fn walking_with(walk: fn(&Path, &Walking)) -> Self {
        Self {
            searching: Arc::default(),
            walk,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Found {
    /// What a session in the folder has checked out: the repositories it
    /// follows, at most [`MAX_REPOS`], or no repository when it follows
    /// none and the search ended; `None` where git reads it
    /// ([`Self::or_git`]).
    pub(in crate::app::daemon_host) fn checkout(&self) -> Option<Checkout> {
        let Self::Folder {
            followed,
            cut_short,
            ..
        } = self
        else {
            return None;
        };
        if followed.is_empty() && !cut_short {
            return Some(Checkout::NotGit);
        }
        let kept = followed.len().min(MAX_REPOS);
        Some(Checkout::Repos {
            repos: followed[..kept].to_vec(),
            left_out: followed.len() - kept,
            cut_short: *cut_short,
        })
    }

    /// What git read the folder has checked out, `by_git`, as a session
    /// shows it: no repository after a search that could not tell says it
    /// was cut short.
    pub(in crate::app::daemon_host) fn or_git(&self, by_git: Checkout) -> Checkout {
        match (self, by_git) {
            (Self::Unknown, Checkout::NotGit) => Checkout::Repos {
                repos: Vec::new(),
                left_out: 0,
                cut_short: true,
            },
            (_, by_git) => by_git,
        }
    }

    /// Each repository the folder holds, as `rho/git/repos` answers them,
    /// and whether the search was cut short.
    pub(in crate::app::daemon_host) fn repos(&self) -> (Vec<FolderRepo>, bool) {
        match self {
            Self::InRepo => (Vec::new(), false),
            Self::Unknown => (Vec::new(), true),
            Self::Folder {
                repos, cut_short, ..
            } => {
                let repos = repos
                    .iter()
                    .filter_map(|repo| {
                        repo.to_str()
                            .map(|folder| FolderRepo::new(HostPath::new(folder)))
                    })
                    .collect();
                (repos, *cut_short)
            }
        }
    }
}

/// What a search found, as far as it got.
fn found(progress: &Progress) -> Found {
    match progress.in_repo {
        Some(true) => return Found::InRepo,
        Some(false) => {}
        // A search that could not start is git's to answer.
        None if progress.done => return Found::InRepo,
        None => return Found::Unknown,
    }
    let mut seen: Vec<&Seen> = progress.repos.iter().collect();
    // Newest first; one with no time last, then by folder.
    seen.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.folder.cmp(&b.folder)));
    let followed = seen
        .iter()
        .filter_map(|seen| {
            Some(HeldRepo {
                folder: seen.folder.clone(),
                branch: seen.branch.clone()?,
            })
        })
        .collect();
    Found::Folder {
        repos: seen.into_iter().map(|seen| seen.folder.clone()).collect(),
        followed,
        cut_short: !progress.done,
    }
}

/// What a folder's search has found so far.
#[derive(Clone, Debug, Default)]
struct Progress {
    /// Whether the folder is in a repository, once the search could tell.
    in_repo: Option<bool>,
    /// The repositories found, in the order found.
    repos: Vec<Seen>,
    /// How many of them have their branch still to be read.
    reading: usize,
    /// Whether the search ended.
    done: bool,
}

/// A repository a search found.
#[derive(Clone, Debug)]
struct Seen {
    folder: PathBuf,
    /// When it was last used, as [`dot_git::Held::used`] or [`last_used`]
    /// reads it.
    used: Option<SystemTime>,
    /// Its branch to follow, once read: one other than its `origin`'s
    /// default, on a host the registry trusts.
    branch: Option<BranchId>,
}

/// How a repository's checkout reads.
enum Read {
    /// From its `.git` files.
    Files(dot_git::Held),
    /// By git, since its files could read otherwise.
    Git,
}

/// What a search's thread tells it as it reads the folder.
struct Walking {
    progress: Arc<watch::Sender<Progress>>,
    /// Each repository found, by its place in [`Progress::repos`], whose
    /// branch is read off the thread.
    reads: mpsc::UnboundedSender<(usize, Read)>,
}

impl Walking {
    fn in_repo(&self, in_repo: bool) {
        self.progress
            .send_modify(|progress| progress.in_repo = Some(in_repo));
    }

    /// Tells the search of the repository at `folder`; `false` once
    /// nothing waits for more.
    fn found(&self, folder: PathBuf, used: Option<SystemTime>, read: Read) -> bool {
        let mut at = 0;
        self.progress.send_modify(|progress| {
            at = progress.repos.len();
            progress.repos.push(Seen {
                folder,
                used,
                branch: None,
            });
            progress.reading += 1;
        });
        self.reads.send((at, read)).is_ok()
    }
}

/// Searches `folder`: `walk` reads it on a thread of its own, and each
/// repository it finds has its branch read here, by git where its files
/// can't say, one at a time, until the walk and every read end.
async fn run(
    forges: &ForgeRegistry,
    folder: &Path,
    walk: fn(&Path, &Walking),
    progress: &Arc<watch::Sender<Progress>>,
) {
    let (reads, mut read) = mpsc::unbounded_channel();
    let walking = Walking {
        progress: Arc::clone(progress),
        reads,
    };
    let at = folder.to_path_buf();
    // Not a blocking task of the runtime, which its stop would wait for.
    let started = std::thread::Builder::new()
        .name("folder-repos".into())
        .spawn(move || walk(&at, &walking));
    if let Err(error) = started {
        tracing::warn!(%error, "could not start looking for the repositories in a folder");
        return;
    }
    while let Some((at, how)) = read.recv().await {
        let folder = progress.borrow().repos[at].folder.clone();
        let branch = match how {
            Read::Files(held) => files_branch(forges, held).await,
            Read::Git => checkout::held_branch_by_git(forges, &folder).await,
        };
        progress.send_modify(|progress| {
            progress.repos[at].branch = branch;
            progress.reading -= 1;
        });
    }
}

/// The branch to follow in a repository whose `.git` files read as `held`.
async fn files_branch(forges: &ForgeRegistry, held: dot_git::Held) -> Option<BranchId> {
    let on = match &held.repo.head {
        Some(GitHead::Branch { reference }) => reference.strip_prefix("refs/heads/")?,
        // Detached, or a kind this daemon does not know.
        _ => return None,
    };
    checkout::held_branch(
        forges,
        on.to_owned(),
        held.repo.origin_url.as_deref(),
        held.origin_head.as_deref(),
    )
    .await
}

/// Reads the repositories `folder` holds into `walking`, from their files
/// where the daemon's environment lets git read them as written; none when
/// it is in a repository, or may be. Blocking: it reads folders.
fn walk(folder: &Path, walking: &Walking) {
    let in_repo = folder
        .ancestors()
        .any(|dir| may_hold_git(dir) || may_be_git_dir(dir));
    walking.in_repo(in_repo);
    if in_repo {
        return;
    }
    let files = dot_git::Files::for_environment(&ClientEnvironment::of_this_process());
    let found = |folder: PathBuf| {
        let (used, read) = match files.map(|files| files.held(&folder)) {
            Some(Ok(Some(held))) => (held.used, Read::Files(held)),
            // Gone since the walk found it.
            Some(Ok(None)) => return true,
            Some(Err(dot_git::AskGit)) | None => (last_used(&folder), Read::Git),
        };
        walking.found(folder, used, read)
    };
    for child in subfolders(folder) {
        let more = if may_hold_git(&child) {
            found(child)
        } else {
            subfolders(&child)
                .into_iter()
                .filter(|grandchild| may_hold_git(grandchild))
                .all(&found)
        };
        if !more {
            return;
        }
    }
}

/// When the repository at `folder`, whose `.git` files git must read, was
/// last used, as far as they say without being read: when its `HEAD` or
/// its index last changed, as [`dot_git::Files::held`] reads it, or else,
/// for a `.git` that is a file, when that did.
fn last_used(folder: &Path) -> Option<SystemTime> {
    let dot_git = folder.join(".git");
    let modified = |path: &Path| std::fs::metadata(path).and_then(|metadata| metadata.modified());
    let inside = ["HEAD", "index"]
        .into_iter()
        .filter_map(|file| modified(&dot_git.join(file)).ok())
        .max();
    inside.or_else(|| modified(&dot_git).ok())
}

/// Whether `dir` has a `.git` of its own, or may: one that can't be looked
/// at counts, so a repository is never taken for a folder of them.
fn may_hold_git(dir: &Path) -> bool {
    may_have(dir, ".git")
}

/// Whether `dir` may be a bare repository or a git dir itself, which has
/// a `HEAD`, as git's own search, and `dot_git`'s, takes it.
fn may_be_git_dir(dir: &Path) -> bool {
    may_have(dir, "HEAD")
}

/// Whether `dir` has an entry `name`, or may: one that can't be looked at
/// counts.
fn may_have(dir: &Path, name: &str) -> bool {
    match std::fs::symlink_metadata(dir.join(name)) {
        Ok(_) => true,
        Err(error) => !is_missing(&error),
    }
}

/// The folders in `dir` a walk goes into, by name: none hidden, no
/// symlink, and none whose name is not UTF-8, which a host call can't name.
/// None when `dir` can't be read.
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names.into_iter().map(|name| dir.join(name)).collect()
}

#[cfg(test)]
#[path = "folder_repos_tests.rs"]
mod tests;
