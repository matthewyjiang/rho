use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;
use rho_protocol::methods::{GitHead, GitRepo};
#[cfg(unix)]
use rho_protocol::ClientEnvironment;
#[cfg(unix)]
use rho_sdk::SessionId;
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedSender;

use super::{super::dot_git::Held, followed, walk, FolderRepos, Found, Repo, Walked};
#[cfg(unix)]
use crate::app::pull_requests::{checkout::resolve, PullRequests};
use crate::{
    app::pull_requests::{
        checkout::{Checkout, CutShort, HeldRepo, Worktree, MAX_REPOS},
        BranchId, ForgeRegistry, Head, RepoId, ScriptedForge,
    },
    config::ForgesConfig,
    git::test_git::git,
};
use rho_host_process::user_login::UserLogin;
#[cfg(unix)]
use rho_tui_pty::write_program;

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

/// The repository at `folder`, not followed.
fn held(folder: PathBuf) -> Repo {
    Repo {
        folder,
        checkout: None,
    }
}

/// The repository at `folder`, followed on `branch` of acme/`name` on
/// github.com.
fn on_branch(folder: PathBuf, name: &str, branch: &str) -> Repo {
    let repo = RepoId {
        host: "github.com".to_owned(),
        owner: "acme".to_owned(),
        name: name.to_owned(),
    };
    Repo {
        folder,
        checkout: Some(Checkout::Branch {
            branch: BranchId {
                repo,
                head: Head::Branch(branch.to_owned()),
            },
            worktree: Worktree::Shared,
            builds_on: Vec::new(),
        }),
    }
}

// Covers: a folder in no repository holds each folder one or two below it
// with a `.git` of its own, most recently used first, and follows those on
// a branch other than their origin's default on a trusted host; a hidden
// folder, a symlink, a repository's own folders and one three below are
// not searched, and a repository on its default branch, or with no origin,
// is held but not followed. A file named `HEAD` in the folder makes it no
// bare repository. Otherwise a folder of clones pulls in every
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
    std::fs::write(root.join("HEAD"), "notes\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("app"), root.join("link")).unwrap();
    let forges = forges();

    let found = find(&forges, root).await;

    assert_eq!(
        found,
        Found::Folder {
            repos: vec![
                held(root.join("tools")),
                on_branch(root.join("app"), "app", "feature"),
                on_branch(root.join("src/web"), "web", "fix"),
                held(root.join("src/lib")),
            ],
            cut_short: None,
        }
    );
}

// Covers: a bare repository is none of those a folder holds, and its
// worktrees are, wherever they stand up to two below the folder: beside a
// bare `.git`, beside a `.git` file that names a bare one, inside a bare
// repository's own folder, or with `core.bare` moved to its worktree config.
// Otherwise a client lists a repository with no files to show in place of
// the ones a person works in. A quoted value elsewhere in its config, as git
// writes for a Windows path or a branch with a `#`, changes nothing; one
// whose worktree config makes it not bare, in a way only git reads, is held.
// Owner: daemon host (`folder_repos`), filesystem and git.
#[tokio::test]
async fn a_bare_repositorys_worktrees_are_held_and_it_is_not() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let seed = root.join(".seed");
    repo(&seed, "main", None, None, 0);
    git(&seed, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
    let bare = |at: &Path| {
        let (from, to) = (seed.to_str().unwrap(), at.to_str().unwrap());
        git(root, &["clone", "--quiet", "--bare", from, to]);
    };
    let worktree = |of: &Path, at: &str| {
        git(of, &["worktree", "add", "--quiet", at]);
        of.join(at)
    };
    let [beside, pointed, moved] = ["beside", "pointed", "moved"].map(|name| root.join(name));
    bare(&beside.join(".git"));
    git(&beside, &["config", "remote.origin.url", r"C:\seed"]);
    git(
        &beside,
        &["config", "branch.one.merge", "refs/heads/fix#12"],
    );
    bare(&pointed.join(".bare"));
    std::fs::write(pointed.join(".git"), "gitdir: ./.bare\n").unwrap();
    bare(&moved.join(".git"));
    git(&moved, &["config", "extensions.worktreeConfig", "true"]);
    git(&moved, &["config", "--unset", "core.bare"]);
    git(&moved, &["config", "--worktree", "core.bare", "true"]);
    let checked_out = root.join("checked-out");
    bare(&checked_out.join(".git"));
    git(
        &checked_out,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let own = checked_out.join(".git/config.worktree");
    std::fs::write(own, "[core]\n\tbare = \"false\"\n").unwrap();
    let named = root.join("named.git");
    bare(&named);
    bare(&root.join("src/alone/.git"));
    let mut expected = vec![
        worktree(&beside, "one"),
        worktree(&beside, "two"),
        worktree(&pointed, "three"),
        worktree(&moved, "four"),
        worktree(&named, "five"),
        checked_out,
    ];
    expected.sort();

    let found = find(&forges(), root).await;

    let Found::Folder { repos, cut_short } = found else {
        panic!("in no repository");
    };
    let mut folders: Vec<_> = repos.into_iter().map(|repo| repo.folder).collect();
    folders.sort();
    assert_eq!((folders, cut_short), (expected, None));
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
// repository.
// Owner: daemon host (`folder_repos`).
#[test]
fn a_folder_follows_at_most_the_most_recent_and_counts_the_rest() {
    let repos = |count: usize| -> Vec<Repo> {
        (0..count)
            .map(|ix| on_branch(PathBuf::from(format!("/work/r{ix}")), "app", "feature"))
            .collect()
    };
    let following = |count, left_out| Checkout::Repos {
        repos: repos(count)
            .into_iter()
            .map(|Repo { folder, checkout }| HeldRepo {
                folder,
                checkout: checkout.unwrap(),
            })
            .collect(),
        left_out,
    };
    let cases = [
        (
            "none",
            vec![held(PathBuf::from("/work/on-default"))],
            Checkout::NotGit,
        ),
        ("two", repos(2), following(2, 0)),
        (
            "one past the most",
            repos(MAX_REPOS + 1),
            following(MAX_REPOS, 1),
        ),
    ];
    for (name, repos, expected) in cases {
        assert_eq!(followed(repos, Worktree::Shared), expected, "{name}");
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

    let folder = |repos| Found::Folder {
        repos,
        cut_short: None,
    };
    assert_eq!(
        (before, after),
        (
            folder(vec![
                on_branch(root.join("old"), "old", "fix"),
                held(root.join("app")),
            ]),
            folder(vec![
                on_branch(root.join("app"), "app", "feature"),
                on_branch(root.join("web"), "web", "fix"),
            ]),
        )
    );
}

// Covers: on the host of an adapter, a folder's repositories are looked up
// as a single checkout is: with the commit each is at, a detached head with
// a commit of its own too, one at `origin`'s commit not at all; and an
// adapter that hangs holds up no look at the folder. Once it says it goes
// by commit, that commit is asked about; once it says it goes by branch,
// the branch is, and the detached head goes. Otherwise a change pushed from
// a detached head never shows in a folder, or one dead adapter stalls every
// list.
// Owner: daemon host (`folder_repos`), OS/process (git)
// Unix only: the adapter is a shell script.
#[cfg(unix)]
#[tokio::test]
async fn a_folders_repositories_are_looked_up_by_commit_as_a_single_one_is() {
    const NOW: u64 = 1_800_000_000_000;
    let dir = TempDir::new().unwrap();
    let (root, adapter) = (dir.path().join("work"), dir.path().join("adapter"));
    let asked = dir.path().join("asked");
    for (name, own_commit, on) in [
        ("behind", false, "--detach"),
        ("detached", true, "--detach"),
        ("feature", true, "-bfeature"),
    ] {
        let folder = root.join(name);
        let origin = format!("git@git.example.com:acme/{name}.git");
        repo(&folder, "main", Some(&origin), Some("main"), 0);
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "commit"];
        git(&folder, &commit);
        git(&folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&folder, &["checkout", "--quiet", on]);
        if own_commit {
            git(&folder, &commit);
        }
    }
    let config: ForgesConfig = toml_edit::de::from_str(&format!(
        r#""git.example.com".command = ["{}"]"#,
        adapter.display()
    ))
    .unwrap();
    let home = dir.path().to_str().unwrap();
    let login: ClientEnvironment = [("HOME", home), ("PATH", "/usr/bin:/bin")]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let oid = |name: &str| git(&root.join(name), &["rev-parse", "HEAD"]);
    let both = vec!["detached", "feature"];

    for (says, asks, left) in [
        (
            r#","lookup":"commit""#,
            vec![oid("detached"), oid("feature")],
            both.clone(),
        ),
        ("", vec!["feature".to_owned()], vec!["feature"]),
    ] {
        write_program(&adapter, "#!/bin/sh\nexec sleep 600\n");
        let config = config.clone();
        let forges = ForgeRegistry::for_daemon(Arc::new(UserLogin::given(login.clone())))
            .following(Box::new(move || {
                Box::pin(std::future::ready(config.clone()))
            }));
        let state = TempDir::new().unwrap();
        let service = PullRequests::open(state.path(), forges);
        let session = SessionId::new();
        let folders = |now| -> Vec<String> {
            let repos = service.view(&session, now).repos.into_iter();
            let mut names: Vec<String> = repos
                .map(|repo| repo.folder.as_str().rsplit('/').next().unwrap().to_owned())
                .collect();
            names.sort();
            names
        };

        // Either would wait for the adapter's `sleep` if it asked it.
        let found = find(service.forges(), &root).await;
        let Found::Folder { repos, cut_short } = found.clone() else {
            panic!("{found:?}");
        };
        assert_eq!(cut_short, None, "{says}");
        for repo in repos {
            let single = resolve(service.forges(), &repo.folder, Worktree::Shared)
                .await
                .unwrap();
            let looked_up = !repo.folder.ends_with("behind");
            assert_eq!(repo.checkout, looked_up.then_some(single), "{says}");
        }
        let look = found
            .checkout(service.forges(), &root, Worktree::Shared)
            .await;
        service.list(&session, look, NOW);
        assert_eq!(folders(NOW), both, "{says}: before it described itself");

        write_program(
            &adapter,
            &format!(
                "#!/bin/sh\nif [ \"$1\" = describe ]; then cat > /dev/null; echo '{{\"protocol\":1,\"name\":\"Fake\"{says}}}'; else cat >> '{}'; echo null; fi\n",
                asked.display()
            ),
        );
        service.tick(NOW).await;
        let requests = std::fs::read_to_string(&asked).unwrap();
        std::fs::remove_file(&asked).unwrap();
        assert_eq!(requests.matches("acme").count(), asks.len(), "{requests}");
        for ask in asks {
            assert!(requests.contains(&ask), "{says}: {ask} in {requests}");
        }
        assert_eq!(folders(NOW), left, "{says}: once it did");
    }
}

// Covers: a search of many repositories reads the config once, not for each
// answer, and the next search reads it again.
// Owner: daemon host (`folder_repos`)
#[tokio::test]
async fn a_search_reads_the_config_once() {
    let dir = TempDir::new().unwrap();
    for name in ["one", "two", "three"] {
        let origin = format!("https://git.example.com/acme/{name}.git");
        let folder = dir.path().join(name);
        repo(&folder, "feature", Some(&origin), Some("main"), 0);
    }
    let entry: ForgesConfig = toml_edit::de::from_str(r#""git.example.com".gh = "gh""#).unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&reads);
    // Its entry is added after the first read.
    let forges = ForgeRegistry::from(ScriptedForge::new()).following(Box::new(move || {
        let now = match count.fetch_add(1, Ordering::SeqCst) {
            0 => ForgesConfig::default(),
            _ => entry.clone(),
        };
        Box::pin(std::future::ready(now))
    }));
    let forges = Arc::new(forges);

    let mut followed = Vec::new();
    for _ in 0..2 {
        let Found::Folder { repos, .. } = find(&forges, dir.path()).await else {
            panic!("in a repository");
        };
        followed.push(repos.iter().filter(|repo| repo.checkout.is_some()).count());
    }

    assert_eq!((followed, reads.load(Ordering::SeqCst)), (vec![0, 3], 2));
}

/// How many times [`tell_then_hang`] started, and whether one returned.
static WALKS: AtomicUsize = AtomicUsize::new(0);
static WALK_RETURNED: AtomicBool = AtomicBool::new(false);
/// How far [`tell_then_hang`] is: whether it told all it does, and whether
/// it may return.
static HUNG: (Mutex<(bool, bool)>, Condvar) = (Mutex::new((false, false)), Condvar::new());

/// Tells of the repository `app` in the folder, as [`walk`] reads one from
/// its files, then hangs as a read of a disk that stopped answering does.
fn tell_then_hang(folder: &Path, tell: &UnboundedSender<Walked>) {
    WALKS.fetch_add(1, Ordering::SeqCst);
    let head = GitHead::Branch {
        reference: "refs/heads/feature".to_owned(),
    };
    let origin = "git@github.com:acme/app.git".to_owned();
    let held = Held {
        repo: GitRepo::new(Some(head), Some(origin)),
        origin_head: Some("main".to_owned()),
        used: None,
    };
    let folder = folder.join("app");
    let told = tell.send(Walked::Repo {
        folder,
        used: None,
        held: Some(held),
    });
    assert!(told.is_ok());
    let (state, changed) = &HUNG;
    let mut state = state.lock().unwrap();
    state.0 = true;
    changed.notify_all();
    drop(changed.wait_while(state, |state| !state.1).unwrap());
    WALK_RETURNED.store(true, Ordering::SeqCst);
}

// Covers: a search that hangs answers at its limit with what it found by
// then, marked cut short; a look beside it, and one after it while the
// thread still hangs, get that answer at once instead of starting another;
// and the runtime stops without waiting for the thread. Otherwise one
// session's folder on a dead disk holds up every session's list, starts a
// thread or waits the limit again on each one, and keeps the daemon from
// stopping on SIGTERM.
// Owner: daemon host (`folder_repos`).
#[test]
fn a_search_past_its_limit_answers_what_it_found_and_holds_up_no_stop() {
    let root = PathBuf::from("/work");
    let (forges, repos) = (forges(), FolderRepos::walking_with(tell_then_hang));

    let (looks, again, waited_again) = paused_clock().block_on(async {
        drop(repos.search(&forges, &root));
        // Blocks the runtime's one thread on purpose: the search's clock
        // starts once the folder's thread told all it does.
        let (state, changed) = &HUNG;
        drop(changed.wait_while(state.lock().unwrap(), |state| !state.0));
        let looks = tokio::join!(repos.look(&forges, &root), repos.look(&forges, &root));
        let answered = tokio::time::Instant::now();
        let again = repos.look(&forges, &root).await;
        (looks, again, answered.elapsed())
    });
    let returned = WALK_RETURNED.load(Ordering::SeqCst);
    let (state, changed) = &HUNG;
    state.lock().unwrap().1 = true;
    changed.notify_all();

    let cut_short = || Found::Folder {
        repos: vec![on_branch(root.join("app"), "app", "feature")],
        cut_short: Some(CutShort::Walking),
    };
    assert_eq!(
        (looks, again, waited_again),
        ((cut_short(), cut_short()), cut_short(), Duration::ZERO)
    );
    assert_eq!((WALKS.load(Ordering::SeqCst), returned), (1, false));
}

/// Whether [`walk_and_say`] told all it tells, its end included.
static WALKED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn walk_and_say(folder: &Path, tell: &UnboundedSender<Walked>) {
    walk(folder, tell);
    let _ = tell.send(Walked::End);
    *WALKED.0.lock().unwrap() = true;
    WALKED.1.notify_all();
}

// Covers: a repository whose git hangs, as one whose config includes a
// file on a dead disk, holds up none of the others: at the limit the
// search answers each one its files say, and that one with no branch,
// as the one it could not read. Otherwise one bad clone hides the pull
// requests of every repository beside it.
// Owner: daemon host (`folder_repos`), filesystem and git.
#[cfg(unix)]
#[test]
fn a_git_that_hangs_hides_no_other_repository() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().to_path_buf();
    let origin = |name: &str| format!("git@github.com:acme/{name}.git");
    // The one git reads is found first.
    repo(&root.join("a"), "feature", Some(&origin("a")), None, 20);
    repo(&root.join("b"), "feature", Some(&origin("b")), None, 10);
    // Git opens a config it includes, and a pipe nobody writes to never
    // opens.
    let pipe = std::ffi::CString::new(root.join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: `pipe` is a NUL-terminated string that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let config = root.join("a/.git/config");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[include]\n\tpath = ../../pipe\n");
    std::fs::write(&config, text).unwrap();
    let (forges, repos) = (forges(), FolderRepos::walking_with(walk_and_say));

    let found = paused_clock().block_on(async {
        drop(repos.search(&forges, &root));
        // As above.
        let walked = WALKED.0.lock().unwrap();
        drop(WALKED.1.wait_while(walked, |walked| !*walked));
        repos.look(&forges, &root).await
    });

    assert_eq!(
        found,
        Found::Folder {
            repos: vec![
                held(root.join("a")),
                on_branch(root.join("b"), "b", "feature"),
            ],
            cut_short: Some(CutShort::Reading {
                unread: [root.join("a")].into(),
            }),
        }
    );
}

/// A runtime on tokio's paused clock: a limit passes once nothing else can
/// run.
fn paused_clock() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
}
