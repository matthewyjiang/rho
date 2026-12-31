//! The repositories a folder in no repository holds, as when several are
//! checked out side by side under the one folder a session starts in: each
//! folder up to two below it with a `.git` of its own, as `<folder>/<repo>`
//! and `<folder>/src/<repo>`. Hidden folders and symlinks are passed over,
//! and a repository's own folders are not searched, so its submodules and
//! nested clones are not counted. A bare repository has no files checked out,
//! so it is none of them, and its folder is searched as any other: its
//! worktrees often stand beside its `.git`.
//!
//! Whether the folder is in a repository is read from what it and each
//! folder above it have, a `.git` or a bare repository's `HEAD`, `objects`
//! and `refs`, never asked of git: git that
//! is slow or fails leaves a repository one, so one with submodules under
//! `src/` never reads as a folder of repositories, nor a bare repository's
//! folder as one in none.
//!
//! [`FolderRepos`] searches a folder each time a client lists or shows a
//! session in it, or asks `rho/git/repos` of it, and keeps nothing after:
//! a `git init`, a clone or a branch switched in a terminal shows on the
//! next one. Each repository's branch, `origin` and default branch are read
//! from its `.git` files ([`dot_git::Files::held`]), and by git only where
//! those could read otherwise, or where a forge adapter may go by commit.
//! Only one on a branch other than its `origin`'s default is followed, or
//! with commits of its own such an adapter is asked by, so a folder of
//! clones on their default branches looks up nothing.
//!
//! A search has [`SEARCH_LIMIT`], git included: what it found by then is
//! the answer, marked cut short, and git still running is ended. Its
//! folders are read on a thread of its own, which the daemon's stop never
//! waits for, so a disk that stopped answering under one session's folder
//! holds up no other session and no stop. Each folder has at most one
//! search at a time: a look while one runs gets that one's answer, so a
//! folder that hangs costs one thread. A thread that hangs can't be ended,
//! so a folder with a hung mount below it keeps its first answer until the
//! mount answers again.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use futures_util::{stream::FuturesUnordered, StreamExt as _};
use rho_protocol::{methods::GitHead, ClientEnvironment};
use tokio::sync::{mpsc, watch, OnceCell, Semaphore};

use super::dot_git;
use rho_git::git::{may_be_in_repository, may_have};
use rho_pull_requests::{
    checkout::{self, Checkout, CutShort, HeldRepo, Looked, Worktree, MAX_REPOS, RESOLVES_AT_ONCE},
    ForgeRegistry,
};

/// The longest a folder's search takes to answer, git included.
//
// Reading a folder of 30 clones from their files takes a few milliseconds;
// this is for a disk that stopped answering, or a git that hangs, so one
// such folder adds no more than this to the list of every session.
pub(in crate::app::daemon_host) const SEARCH_LIMIT: Duration = Duration::from_secs(2);

/// The folders being searched, each by its one search under way; shared by
/// every session and `rho/git/repos`.
#[derive(Debug)]
pub(in crate::app::daemon_host) struct FolderRepos {
    /// Each search's answer, `None` until it has one.
    searching: Arc<Mutex<HashMap<PathBuf, watch::Receiver<Option<Found>>>>>,
    /// Reads a folder, on the search's own thread: [`walk`], or a test's.
    walk: fn(&Path, &mpsc::UnboundedSender<Walked>),
}

impl Default for FolderRepos {
    fn default() -> Self {
        Self {
            searching: Arc::default(),
            walk,
        }
    }
}

/// What a search of a folder found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Found {
    /// It is in a repository, or its `.git` files can't say it is not:
    /// git says what it has checked out.
    InRepo,
    /// It is in none, and holds `repos`, most recently used first, if any.
    /// `cut_short` when the search stopped at its limit, so there may be
    /// more, or, with none found, the folder may be in a repository; or when
    /// git did not say what some of `repos` have checked out.
    Folder {
        repos: Vec<Repo>,
        cut_short: Option<CutShort>,
    },
}

/// A repository a folder in none holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct Repo {
    /// Its folder, absolute.
    pub(in crate::app::daemon_host) folder: PathBuf,
    /// What it has checked out, when that is followed: a branch other than
    /// its `origin`'s default, or a commit its host's adapter is asked by,
    /// on a host the registry trusts. `None` too when the search was cut
    /// short before it was read, or git did not say.
    checkout: Option<Checkout>,
}

/// What a search's thread tells it of the folder, as it reads it.
enum Walked {
    /// It is in a repository, or may be.
    InRepo,
    /// It holds the repository at `folder`, last used at `used`; `held` is
    /// what its `.git` files say, `None` where git must read it.
    Repo {
        folder: PathBuf,
        used: Option<SystemTime>,
        held: Option<dot_git::Held>,
    },
    /// It read all it reads. A thread that can't start never says so.
    End,
}

impl Found {
    /// What `workspace`, which is `worktree` and where a look found this,
    /// has checked out: the repositories it holds, when it is in none;
    /// else what git says.
    pub(in crate::app::daemon_host) async fn checkout(
        self,
        forges: &ForgeRegistry,
        workspace: &Path,
        worktree: Worktree,
    ) -> Looked {
        match self {
            Self::InRepo => match checkout::resolve(forges, workspace, worktree).await {
                Ok(checkout) => checkout.into(),
                Err(checkout::Unanswered) => Looked {
                    checkout: Checkout::NotGit,
                    cut_short: Some(CutShort::Walking),
                },
            },
            Self::Folder { repos, cut_short } => Looked {
                checkout: followed(repos, worktree),
                cut_short,
            },
        }
    }
}

impl FolderRepos {
    /// What `folder` holds now, as its search answers within
    /// [`SEARCH_LIMIT`].
    pub(in crate::app::daemon_host) async fn look(
        &self,
        forges: &Arc<ForgeRegistry>,
        folder: &Path,
    ) -> Found {
        let mut answer = self.search(forges, folder);
        let answered = answer.wait_for(Option::is_some).await;
        // A search that stopped without one, as when the daemon stops,
        // reads as one cut short.
        answered
            .ok()
            .and_then(|found| found.clone())
            .unwrap_or(Found::Folder {
                repos: Vec::new(),
                cut_short: Some(CutShort::Walking),
            })
    }

    /// The search of `folder` under way, started now if none is.
    fn search(&self, forges: &Arc<ForgeRegistry>, folder: &Path) -> watch::Receiver<Option<Found>> {
        let mut searching = lock(&self.searching);
        // One whose task is gone, as when a runtime stopped, is not.
        if let Some(answer) = searching
            .get(folder)
            .filter(|answer| answer.has_changed().is_ok())
        {
            return answer.clone();
        }
        let (answer, receiver) = watch::channel(None);
        searching.insert(folder.to_path_buf(), receiver.clone());
        drop(searching);
        let (tell, mut walked) = mpsc::unbounded_channel();
        let (at, walk) = (folder.to_path_buf(), self.walk);
        // Not a blocking task of the runtime, which its stop would wait for.
        let started = std::thread::Builder::new()
            .name("folder-repos".into())
            .spawn(move || {
                walk(&at, &tell);
                // Nobody waits any more when this fails.
                let _ = tell.send(Walked::End);
            });
        if let Err(error) = started {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::machine_git::folder_repos", %error, "could not start looking for the repositories in a folder");
        }
        let (searching, forges) = (Arc::clone(&self.searching), Arc::clone(forges));
        let at = folder.to_path_buf();
        tokio::spawn(async move {
            let found = read(&forges, &mut walked).await;
            if !walked.is_closed() {
                // The thread still reads: every look until it ends gets this.
                answer.send_replace(Some(found.clone()));
                while walked.recv().await.is_some() {}
            }
            // Gone first, so a look from now on searches anew.
            lock(&searching).remove(&at);
            answer.send_replace(Some(found));
        });
        receiver
    }

    /// One that reads folders with `walk`.
    #[cfg(test)]
    fn walking_with(walk: fn(&Path, &mpsc::UnboundedSender<Walked>)) -> Self {
        Self {
            searching: Arc::default(),
            walk,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a session in a folder that is `whose` and holds `repos` has checked
/// out: those it follows, at most [`MAX_REPOS`], each whose the folder is,
/// or no repository when it follows none.
fn followed(repos: Vec<Repo>, whose: Worktree) -> Checkout {
    let mut repos: Vec<HeldRepo> = repos
        .into_iter()
        .filter_map(|Repo { folder, checkout }| Some((folder, checkout?)))
        .map(|(folder, mut checkout)| {
            if let Checkout::Branch { worktree, .. } = &mut checkout {
                *worktree = whose;
            }
            HeldRepo { folder, checkout }
        })
        .collect();
    if repos.is_empty() {
        return Checkout::NotGit;
    }
    let left_out = repos.len().saturating_sub(MAX_REPOS);
    repos.truncate(MAX_REPOS);
    Checkout::Repos { repos, left_out }
}

/// What a folder's thread tells of it through `walked`, with each
/// repository's checkout: read from its files at once, or by git,
/// [`RESOLVES_AT_ONCE`] at a time in this folder, so one full of hanging
/// gits holds up no other folder's. Past [`SEARCH_LIMIT`], what was found
/// and read by then; git still running is ended.
async fn read(forges: &ForgeRegistry, walked: &mut mpsc::UnboundedReceiver<Walked>) -> Found {
    let gits = Semaphore::new(RESOLVES_AT_ONCE);
    let trusted = OnceCell::new();
    let (mut in_repo, mut ended) = (false, false);
    let mut repos: Vec<(Option<SystemTime>, Repo)> = Vec::new();
    let mut unread: HashSet<PathBuf> = HashSet::new();
    let reading = async {
        let mut checkouts = FuturesUnordered::new();
        loop {
            tokio::select! {
                Some(walked) = walked.recv() => match walked {
                    Walked::InRepo => in_repo = true,
                    Walked::End => ended = true,
                    Walked::Repo { folder, used, held } => {
                        let (ix, gits, at) = (repos.len(), &gits, folder.clone());
                        let trusted = &trusted;
                        checkouts.push(async move {
                            let forges = trusted.get_or_init(|| forges.as_of_now()).await;
                            let by_files = match held {
                                Some(held) => by_files(forges, held).await,
                                None => Err(checkout::AskGit),
                            };
                            let checkout = match by_files {
                                Ok(checkout) => Ok(checkout),
                                Err(checkout::AskGit) => {
                                    let _turn = gits.acquire().await;
                                    checkout::held_by_git(forges, &at).await
                                }
                            };
                            (ix, checkout)
                        });
                        unread.insert(folder.clone());
                        repos.push((used, Repo { folder, checkout: None }));
                    }
                },
                Some((ix, checkout)) = checkouts.next() => {
                    // One git said nothing of stays unread.
                    if let Ok(checkout) = checkout {
                        unread.remove(&repos[ix].1.folder);
                        repos[ix].1.checkout = checkout;
                    }
                }
                // The thread ended and every checkout is read.
                else => break,
            }
        }
    };
    // What it did not get to stays unread.
    let _ = tokio::time::timeout(SEARCH_LIMIT, reading).await;
    if in_repo {
        return Found::InRepo;
    }
    let cut_short = if !ended {
        Some(CutShort::Walking)
    } else if !unread.is_empty() {
        Some(CutShort::Reading { unread })
    } else {
        None
    };
    // Newest first; one with no time last, then by folder.
    repos.sort_by(|(a_used, a), (b_used, b)| {
        (Reverse(a_used), &a.folder).cmp(&(Reverse(b_used), &b.folder))
    });
    Found::Folder {
        repos: repos.into_iter().map(|(_, repo)| repo).collect(),
        cut_short,
    }
}

/// What is followed in a repository whose `.git` files read as `held`.
async fn by_files(
    forges: &ForgeRegistry,
    held: dot_git::Held,
) -> Result<Option<Checkout>, checkout::AskGit> {
    let on = match &held.repo.head {
        Some(GitHead::Branch { reference }) => reference.strip_prefix("refs/heads/"),
        // Detached, or a kind this daemon does not know.
        _ => None,
    };
    let origin = held.repo.origin_url.as_deref();
    checkout::held_by_files(forges, on, origin, held.origin_head.as_deref()).await
}

/// Tells `tell` of the repositories `folder` holds, read from their files
/// where the daemon's environment lets git read them as written; only that
/// it is in a repository when it is, or may be. Blocking: it reads folders.
fn walk(folder: &Path, tell: &mpsc::UnboundedSender<Walked>) {
    if may_be_in_repository(folder) {
        // Nobody waits any more when this fails, as in `search`.
        let _ = tell.send(Walked::InRepo);
        return;
    }
    let files = dot_git::Files::for_environment(&ClientEnvironment::of_this_process());
    // Whether to go on.
    let found = |folder: PathBuf| {
        let (used, held) = match files.map(|files| files.held(&folder)) {
            Some(Ok(Some(held))) => (held.used, Some(held)),
            // Gone since the walk found it.
            Some(Ok(None)) => return true,
            Some(Err(dot_git::AskGit)) | None => (last_used(&folder), None),
        };
        tell.send(Walked::Repo { folder, used, held }).is_ok()
    };
    let checked_out = |dir: &Path| may_have(dir, ".git") && !dot_git::is_bare(dir);
    for child in subfolders(folder) {
        let more = if checked_out(&child) {
            found(child)
        } else {
            subfolders(&child)
                .into_iter()
                .filter(|grandchild| checked_out(grandchild))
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
