use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{walk, FolderRepos, Found, Walking, MAX_REPOS};
use crate::{
    app::pull_requests::{
        checkout::{Checkout, HeldRepo},
        BranchId, ForgeRegistry, RepoId, ScriptedForge,
    },
    git::test_git::git,
};

/// A repository at `folder` on `branch`, with `origin` at `origin` if any
/// and `origin`'s default branch `default` if known, last used `used`
/// seconds into the test.
fn repo(folder: &Path, branch: &str, origin: Option<&str>, default: Option<&str>, used: u64) {
    std::fs::create_dir_all(folder).unwrap();
    git(
        folder,
        &["init", "--quiet", &format!("--initial-branch={branch}")],
    );
    if let Some(url) = origin {
        git(folder, &["remote", "add", "origin", url]);
    }
    if let Some(default) = default {
        let target = format!("refs/remotes/origin/{default}");
        git(
            folder,
            &["symbolic-ref", "refs/remotes/origin/HEAD", &target],
        );
    }
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + used);
    let head = std::fs::File::options()
        .write(true)
        .open(folder.join(".git").join("HEAD"))
        .unwrap();
    head.set_modified(at).unwrap();
}

/// A registry that trusts github.com, as the daemon's does.
fn forges() -> Arc<ForgeRegistry> {
    Arc::new(ForgeRegistry::from(ScriptedForge::new()))
}

/// What a look at `folder` finds, with no search under way before.
async fn find(forges: &Arc<ForgeRegistry>, folder: &Path) -> Found {
    FolderRepos::default().look(forges, folder).await
}

/// `branch` of acme/`name` on github.com, followed at `folder`.
fn followed(folder: PathBuf, name: &str, branch: &str) -> HeldRepo {
    HeldRepo {
        folder,
        branch: BranchId {
            repo: RepoId {
                host: "github.com".to_owned(),
                owner: "acme".to_owned(),
                name: name.to_owned(),
            },
            branch: branch.to_owned(),
        },
    }
}

// Covers: a folder in no repository holds each folder one or two below it
// with a `.git` of its own, most recently used first, and follows those on
// a branch other than their origin's default on a trusted host; a hidden
// folder, a symlink, a repository's own folders and one three below are
// not searched, and a repository on its default branch, or with no origin,
// is held but not followed. Otherwise a folder of clones pulls in every
// one, or a nested clone counts twice.
// Owner: daemon host (`folder_repos`), filesystem and git.
#[tokio::test]
async fn a_folder_holds_the_repositories_up_to_two_below_it() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let github = |name: &str| format!("git@github.com:acme/{name}.git");
    repo(
        &root.join("app"),
        "feature",
        Some(&github("app")),
        Some("main"),
        30,
    );
    repo(
        &root.join("src/lib"),
        "main",
        Some(&github("lib")),
        Some("main"),
        10,
    );
    repo(&root.join("src/web"), "fix", Some(&github("web")), None, 20);
    repo(&root.join("tools"), "feature", None, None, 40);
    repo(
        &root.join("app/vendor/dep"),
        "feature",
        Some(&github("dep")),
        None,
        50,
    );
    repo(
        &root.join(".hidden/x"),
        "feature",
        Some(&github("x")),
        None,
        50,
    );
    repo(&root.join("a/b/c"), "feature", Some(&github("c")), None, 50);
    std::fs::create_dir_all(root.join("notes")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("app"), root.join("link")).unwrap();
    let forges = forges();

    let found = find(&forges, root).await;

    assert_eq!(
        found,
        Found::Folder {
            repos: ["tools", "app", "src/web", "src/lib"]
                .into_iter()
                .map(|folder| root.join(folder))
                .collect(),
            followed: vec![
                followed(root.join("app"), "app", "feature"),
                followed(root.join("src/web"), "web", "fix"),
            ],
            cut_short: false,
        }
    );
}

// Covers: a folder that is in a repository, or whose `.git` can't be
// read as one, holds no repositories, whatever git would say of it: a
// repository's own folder, a folder inside one with a repository below it,
// as a submodule under `src/`, a broken `.git` git fails on, and a bare
// repository and a folder inside it, which have a `HEAD` and no `.git`.
// Otherwise git that is slow or fails turns a repository into a folder of
// them, and a session in a bare repository says it is in none.
// Owner: daemon host (`folder_repos`), filesystem.
#[tokio::test]
async fn a_folder_in_a_repository_holds_none_whatever_git_says() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let top = root.join("top");
    repo(
        &top,
        "feature",
        Some("git@github.com:acme/top.git"),
        None,
        0,
    );
    repo(
        &top.join("src/sub"),
        "feature",
        Some("git@github.com:acme/sub.git"),
        None,
        0,
    );
    let broken = root.join("broken");
    std::fs::create_dir_all(broken.join("src/sub")).unwrap();
    std::fs::write(broken.join(".git"), "not a repository\n").unwrap();
    repo(
        &broken.join("src/sub"),
        "feature",
        Some("git@github.com:acme/sub.git"),
        None,
        0,
    );
    let forges = forges();

    let bare = root.join("bare.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--quiet", "--bare"]);
    repo(
        &bare.join("refs/sub"),
        "feature",
        Some("git@github.com:acme/sub.git"),
        None,
        0,
    );

    for folder in [
        top.clone(),
        top.join("src"),
        broken,
        bare.clone(),
        bare.join("refs"),
    ] {
        let found = find(&forges, &folder).await;
        assert_eq!(found, Found::InRepo, "{}", folder.display());
    }
}

// Covers: a session in a folder follows at most `MAX_REPOS` of its
// repositories, the most recently used, and counts the rest as left out
// rather than dropping them silently; one that follows none reads as no
// repository, unless its search was cut short, which says so, as does no
// repository from git after a search that could not tell.
// Owner: daemon host (`folder_repos`).
#[test]
fn a_folder_follows_at_most_the_most_recent_and_counts_the_rest() {
    let held = |count: usize| -> Vec<HeldRepo> {
        (0..count)
            .map(|ix| followed(PathBuf::from(format!("/work/r{ix}")), "app", "feature"))
            .collect()
    };
    let folder = |followed: Vec<HeldRepo>, cut_short| Found::Folder {
        repos: followed.iter().map(|repo| repo.folder.clone()).collect(),
        followed,
        cut_short,
    };
    let repos = |repos, left_out, cut_short| Checkout::Repos {
        repos,
        left_out,
        cut_short,
    };
    let cases = [
        ("none", folder(Vec::new(), false), Some(Checkout::NotGit)),
        (
            "none yet",
            folder(Vec::new(), true),
            Some(repos(Vec::new(), 0, true)),
        ),
        (
            "two",
            folder(held(2), false),
            Some(repos(held(2), 0, false)),
        ),
        (
            "one past the most",
            folder(held(MAX_REPOS + 1), true),
            Some(repos(held(MAX_REPOS), 1, true)),
        ),
        ("in a repository", Found::InRepo, None),
        ("not known", Found::Unknown, None),
    ];
    for (name, found, expected) in cases {
        assert_eq!(found.checkout(), expected, "{name}");
    }
    let by_git = [
        (Found::Unknown, Checkout::NotGit, repos(Vec::new(), 0, true)),
        (Found::InRepo, Checkout::NotGit, Checkout::NotGit),
    ];
    for (found, git_says, expected) in by_git {
        assert_eq!(found.or_git(git_says), expected, "{found:?}");
    }
}

// Covers: each look searches the folder anew, keeping nothing from the
// last: a repository cloned, a branch switched and a repository removed in
// between all show on the next look. Otherwise a `git init` or a `git
// switch` in a terminal never shows until the daemon restarts.
// Owner: daemon host (`folder_repos`), filesystem and git.
#[tokio::test]
async fn each_look_searches_the_folder_anew() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let github = |name: &str| format!("git@github.com:acme/{name}.git");
    repo(
        &root.join("app"),
        "main",
        Some(&github("app")),
        Some("main"),
        10,
    );
    repo(&root.join("old"), "fix", Some(&github("old")), None, 20);
    let (forges, repos) = (forges(), FolderRepos::default());
    let before = repos.look(&forges, root).await;

    // Written now, so it is the most recently used.
    git(
        &root.join("app"),
        &["symbolic-ref", "HEAD", "refs/heads/feature"],
    );
    std::fs::remove_dir_all(root.join("old")).unwrap();
    repo(&root.join("web"), "fix", Some(&github("web")), None, 30);
    let after = repos.look(&forges, root).await;

    let folder = |repos: &[&str], followed| Found::Folder {
        repos: repos.iter().map(|repo| root.join(repo)).collect(),
        followed,
        cut_short: false,
    };
    assert_eq!(
        (before, after),
        (
            folder(
                &["old", "app"],
                vec![followed(root.join("old"), "old", "fix")]
            ),
            folder(
                &["app", "web"],
                vec![
                    followed(root.join("app"), "app", "feature"),
                    followed(root.join("web"), "web", "fix"),
                ]
            ),
        )
    );
}

/// How many times [`walk_then_hang`] started, and whether one returned.
static WALKS: AtomicUsize = AtomicUsize::new(0);
static WALK_RETURNED: AtomicBool = AtomicBool::new(false);
/// Set to let [`walk_then_hang`] return.
static RELEASED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// [`walk`], then hangs as a read of a disk that stopped answering does,
/// until [`release`], or a long while.
fn walk_then_hang(folder: &Path, walking: &Walking) {
    WALKS.fetch_add(1, Ordering::SeqCst);
    walk(folder, walking);
    let (released, told) = &RELEASED;
    let released = released.lock().unwrap();
    let _released = told
        .wait_timeout_while(released, Duration::from_secs(60), |released| !*released)
        .unwrap();
    WALK_RETURNED.store(true, Ordering::SeqCst);
}

fn release() {
    let (released, told) = &RELEASED;
    *released.lock().unwrap() = true;
    told.notify_all();
}

// Covers: a search that hangs answers at its limit with what it found by
// then, marked cut short; a second look while it runs waits on the same
// search instead of starting another; and the runtime stops without
// waiting for the hung thread. Otherwise one session's folder on a dead
// disk holds up every session's list, starts a thread on each one, and
// keeps the daemon from stopping on SIGTERM.
// Owner: daemon host (`folder_repos`), filesystem.
#[test]
fn a_search_past_its_limit_answers_what_it_found_and_holds_up_no_stop() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    repo(
        &root.join("app"),
        "feature",
        Some("git@github.com:acme/app.git"),
        Some("main"),
        10,
    );
    let (forges, repos) = (forges(), FolderRepos::walking_with(walk_then_hang));
    // On tokio's paused clock: the limit passes once nothing else can run.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();

    let looks = runtime.block_on(async {
        let mut progress = repos.search(&forges, &root);
        // Every repository the walk found has its branch read, and the
        // walk hangs.
        progress
            .wait_for(|progress| !progress.repos.is_empty() && progress.reading == 0)
            .await
            .unwrap();
        tokio::join!(repos.look(&forges, &root), repos.look(&forges, &root))
    });
    drop(runtime);
    let returned = WALK_RETURNED.load(Ordering::SeqCst);
    release();

    let cut_short = || Found::Folder {
        repos: vec![root.join("app")],
        followed: vec![followed(root.join("app"), "app", "feature")],
        cut_short: true,
    };
    assert_eq!(
        (looks, WALKS.load(Ordering::SeqCst), returned),
        ((cut_short(), cut_short()), 1, false)
    );
}
