use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicUsize,
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::git::test_git::git;

/// A folder in no repository holding a repository at each of `folders`,
/// with one commit on `main` unless it is in `empty`.
fn folder_of_repositories(home: &Path, folders: &[&str], empty: &[&str]) -> PathBuf {
    let workspace = home.join("work");
    for folder in folders {
        let repository = workspace.join(folder);
        std::fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        if !empty.contains(folder) {
            std::fs::write(repository.join("shared.txt"), *folder).unwrap();
            git(&repository, &["add", "."]);
            git(&repository, &["commit", "--quiet", "-m", "base"]);
        }
    }
    rho_other_agents::paths::canonicalize(&workspace).unwrap()
}

// Covers: a folder of repositories gets one folder under the root that
// holds a worktree of each at its place in the workspace, all on one new
// branch named for the workspace, each with its repository's files; the
// repositories' own checkouts keep their branch and stay clean.
// Owner: session worktrees (a folder of repositories).
#[tokio::test]
async fn each_repository_gets_a_worktree_at_its_place_on_one_branch() {
    let home = TempDir::new().unwrap();
    let workspace = folder_of_repositories(home.path(), &["api", "src/web"], &[]);
    let root = home.path().join("rho-home/worktrees");
    let repos = [PathBuf::from("api"), PathBuf::from("src/web")];

    let added = add_repos(
        &root,
        &workspace,
        &repos,
        Start::Head,
        Allowed::Nothing,
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    let path = &added.worktree.path;
    let each = |folder: &str| {
        let worktree = path.join(folder);
        (
            git(&worktree, &["branch", "--show-current"]),
            std::fs::read_to_string(worktree.join("shared.txt")).unwrap(),
            git(&workspace.join(folder), &["branch", "--show-current"]),
            git(&workspace.join(folder), &["status", "--porcelain"]),
        )
    };
    let branch = &added.worktree.branch;
    assert_eq!(
        (
            branch.starts_with("rho/work-"),
            path.parent()
                == Some(
                    rho_other_agents::paths::canonicalize(&root)
                        .unwrap()
                        .as_path()
                ),
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            added.worktree.origin.clone(),
            added
                .repos
                .iter()
                .map(|repo| (repo.folder.clone(), repo.started.clone()))
                .collect::<Vec<_>>(),
            each("api"),
            each("src/web"),
        ),
        (
            true,
            true,
            branch.strip_prefix("rho/").map(str::to_owned),
            workspace.clone(),
            vec![
                (repos[0].clone(), Started::Head),
                (repos[1].clone(), Started::Head),
            ],
            (
                branch.clone(),
                "api".to_owned(),
                "main".to_owned(),
                String::new()
            ),
            (
                branch.clone(),
                "src/web".to_owned(),
                "main".to_owned(),
                String::new()
            ),
        )
    );
}

// Covers: when one repository's worktree can't be added, as of a
// repository with no commit yet, the others added go with their branches,
// and so does the folder: nothing is left under the root, and the error is
// that repository's.
// Owner: session worktrees (a folder of repositories).
#[tokio::test]
async fn one_that_fails_leaves_nothing_of_the_others() {
    let home = TempDir::new().unwrap();
    let workspace = folder_of_repositories(home.path(), &["api", "src/new"], &["src/new"]);
    let root = home.path().join("worktrees");
    let repos = [PathBuf::from("api"), PathBuf::from("src/new")];

    let refused = add_repos(
        &root,
        &workspace,
        &repos,
        Start::Head,
        Allowed::Nothing,
        &CancellationToken::new(),
    )
    .await;

    let api = workspace.join("api");
    assert_eq!(
        (
            matches!(
                &refused,
                Err(WorktreeError::Git { repository, .. }) if *repository == workspace.join("src/new")
            ),
            std::fs::read_dir(&root).unwrap().count(),
            git(&api, &["branch", "--list", "rho/*"]),
            worktrees(&api),
        ),
        (true, 0, String::new(), 1),
        "{refused:?}"
    );
}

// Covers: when a repository's checkout fails inside `git worktree add`, as
// for a filter it requires that fails, git keeps the branch it made, and the
// rollback deletes it. The other repository's worktree goes with its branch,
// though a `post-checkout` hook left files in it, one in a read-only folder,
// and locked it. Someone's own worktree whose folder is missing, as on a disk
// not mounted, stays known. Otherwise a failed session start leaves a
// `rho/*` branch or a worktree behind, or forgets someone's.
// Owner: session worktrees (a folder of repositories).
#[cfg(unix)]
#[tokio::test]
async fn a_failed_start_is_undone_and_forgets_no_other_worktree() {
    let home = TempDir::new().unwrap();
    let workspace = folder_of_repositories(home.path(), &["api", "web"], &[]);
    let (api, web) = (workspace.join("api"), workspace.join("web"));
    let away = home.path().join("unmounted");
    for repository in [&api, &web] {
        let away = away.join(repository.file_name().unwrap());
        let add = ["worktree", "add", "--quiet", "-b", "away", path_str(&away)];
        git(repository, &add);
    }
    std::fs::remove_dir_all(&away).unwrap();
    std::fs::write(web.join(".gitattributes"), "*.txt filter=broken\n").unwrap();
    git(&web, &["add", "."]);
    git(&web, &["commit", "--quiet", "-m", "filter"]);
    git(&web, &["config", "filter.broken.smudge", "false"]);
    git(&web, &["config", "filter.broken.required", "true"]);
    post_checkout(
        &api,
        "echo SECRET=1 > .env; mkdir cache; echo x > cache/x; chmod 500 cache; \
         git worktree lock \"$PWD\"",
    );
    let root = home.path().join("worktrees");
    let repos = [PathBuf::from("api"), PathBuf::from("web")];

    let refused = add_repos(
        &root,
        &workspace,
        &repos,
        Start::Head,
        Allowed::All,
        &CancellationToken::new(),
    )
    .await;

    assert_eq!(
        (
            matches!(
                &refused,
                Err(WorktreeError::Git { repository, .. }) if *repository == web
            ),
            std::fs::read_dir(&root).unwrap().count(),
            [&api, &web].map(|repository| (
                git(repository, &["branch", "--list", "rho/*"]),
                worktrees(repository)
            )),
        ),
        (true, 0, [(String::new(), 2), (String::new(), 2)]),
        "{refused:?}"
    );
}

// Covers: when one of several repositories needs a program that only its own
// settings name, though the session trusts projects' hooks, its program never
// starts, and no folder, record or branch is left in any of them.
// Owner: session worktrees (a folder of repositories).
#[cfg(unix)]
#[tokio::test]
async fn one_that_needs_its_own_program_leaves_nothing_of_the_others() {
    let home = TempDir::new().unwrap();
    let workspace = folder_of_repositories(home.path(), &["api", "auth", "web"], &[]);
    let auth = workspace.join("auth");
    let program = home.path().join("program");
    let ran = home.path().join("ran");
    executable(&program, &format!("touch '{}'\ncat", ran.display()));
    git(
        &auth,
        &["config", "filter.x.smudge", program.to_str().unwrap()],
    );
    let info = auth.join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* filter=x\n").unwrap();
    let root = home.path().join("worktrees");
    let repos = ["api", "auth", "web"].map(PathBuf::from);
    let stopping = CancellationToken::new();

    let allowed = Allowed::Project;
    let refused = add_repos(&root, &workspace, &repos, Start::Head, allowed, &stopping).await;

    let of_auth = |refused: &Result<_, WorktreeError>| matches!(refused, Err(WorktreeError::NeedsPrograms(needs)) if needs.repository == auth);
    assert!(of_auth(&refused), "{refused:?}");
    let left = repos.map(|repo| {
        let repository = workspace.join(repo);
        let branches = git(&repository, &["branch", "--list", "rho/*"]);
        (branches, worktrees(&repository))
    });
    let nothing = || (String::new(), 1);
    assert_eq!(
        (
            ran.exists(),
            std::fs::read_dir(&root).unwrap().count(),
            left
        ),
        (false, 0, [nothing(), nothing(), nothing()])
    );
}

// Covers: a hook that puts a link where the rollback deletes, at a worktree,
// above it or at the new folder itself, costs nobody the files the link leads
// to; and what the rollback can't remove is in the error. Otherwise a failed
// session start deletes someone's files, or leaves some unsaid.
// Owner: session worktrees (a folder of repositories).
#[cfg(unix)]
#[tokio::test]
async fn undoing_deletes_nothing_elsewhere_and_says_what_is_left() {
    // What the hook does in the worktree at `src/api`, and what is left under
    // the root, of branches, and whether the error says so.
    let link = |up: &str| {
        // A copy of the worktree is there too, which git takes for it.
        format!(
            "at=$(cd {up} && pwd); cp -R \"$at/.\" \"$KEEP{up}\"; cd /; rm -rf \"$at\"; \
             ln -s \"$KEEP{up}\" \"$at\""
        )
    };
    let lock = "dir=$(git rev-parse --git-common-dir); \
                : > \"$dir/refs/heads/$(git branch --show-current).lock\"";
    let cases = [
        ("the worktree", link("."), (0, false, false)),
        ("above it", link(".."), (0, false, false)),
        ("the folder", link("../.."), (1, true, true)),
        (
            "the folder is gone",
            "at=$(cd ../.. && pwd); cd /; rm -rf \"$at\"".to_owned(),
            (0, false, false),
        ),
        ("its branch is locked", lock.to_owned(), (0, true, true)),
    ];

    let mut undone = Vec::new();
    for (case, hook, _) in &cases {
        let home = TempDir::new().unwrap();
        let workspace = folder_of_repositories(home.path(), &["src/api", "new"], &["new"]);
        let api = workspace.join("src/api");
        let keep = home.path().join("keep/src/api");
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(keep.join("mine.txt"), "mine").unwrap();
        post_checkout(&api, &format!("KEEP='{}/'\n{hook}", keep.display()));
        let root = home.path().join("worktrees");
        let repos = [PathBuf::from("src/api"), PathBuf::from("new")];
        let stopping = CancellationToken::new();
        let refused = add_repos(
            &root,
            &workspace,
            &repos,
            Start::Head,
            Allowed::All,
            &stopping,
        )
        .await;
        let left = (
            std::fs::read_dir(&root).unwrap().count(),
            !git(&api, &["branch", "--list", "rho/*"]).is_empty(),
            matches!(refused, Err(WorktreeError::Kept { .. })),
        );
        undone.push((*case, keep.join("mine.txt").exists(), left));
    }

    let expected = cases.iter().map(|(case, _, left)| (*case, true, *left));
    assert_eq!(undone, expected.collect::<Vec<_>>());
}

/// Has git run `script` in each worktree of `repository` it adds.
#[cfg(unix)]
fn post_checkout(repository: &Path, script: &str) {
    let hook = repository.join(".git/hooks/post-checkout");
    executable(&hook, script);
}

#[cfg(unix)]
fn executable(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    rho_tui_pty::write_program(path, &format!("#!/bin/sh\n{script}\n"));
}

/// How many worktrees `repository` knows, its own checkout included.
fn worktrees(repository: &Path) -> usize {
    let listed = git(repository, &["worktree", "list", "--porcelain"]);
    listed.matches("worktree ").count()
}

fn path_str(path: &Path) -> &str {
    path.to_str().unwrap()
}

// Covers: at most 8 checkouts run at a time, the next one starts when one
// ends, and none starts once one failed or the daemon began to stop, while
// those that run finish. Otherwise a folder of 30 repositories writes 30
// checkouts together, or a stop waits for all of them.
// Owner: session worktrees (a folder of repositories).
#[tokio::test]
async fn eight_check_out_at_a_time_and_none_after_a_failure_or_a_stop() {
    use futures_util::FutureExt as _;
    // Which one fails, whether the daemon stops while the first 8 run, and how
    // many started by then, once one of them ended, and at the end.
    let cases = [
        (None, false, [8, 9, 20], 20),
        (Some(0), false, [8, 8, 8], 8),
        (None, true, [8, 8, 8], 8),
    ];

    for (fails, stops, started, ended) in cases {
        let (gate, count) = (tokio::sync::Semaphore::new(0), &AtomicUsize::new(0));
        let stopping = CancellationToken::new();
        let mut all = Box::pin(until_one_fails(20, &stopping, |ix| {
            let gate = &gate;
            async move {
                count.fetch_add(1, Ordering::Relaxed);
                gate.acquire().await.unwrap().forget();
                match fails == Some(ix) {
                    true => Err(()),
                    false => Ok(()),
                }
            }
        }));

        let mut seen = Vec::new();
        assert_eq!((&mut all).now_or_never(), None);
        seen.push(count.load(Ordering::Relaxed));
        if stops {
            stopping.cancel();
        }
        gate.add_permits(1);
        assert_eq!((&mut all).now_or_never(), None);
        seen.push(count.load(Ordering::Relaxed));
        gate.add_permits(19);
        let outcomes = all.await;
        seen.push(count.load(Ordering::Relaxed));

        assert_eq!(
            (seen, outcomes.len()),
            (started.to_vec(), ended),
            "fails {fails:?}, stops {stops}"
        );
    }
}

/// How long a test waits for git to come to where it holds it.
#[cfg(unix)]
const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(20);

/// Holds the git commands that run [`Held::script`] until it opens.
#[cfg(unix)]
struct Held {
    arrived: tokio::net::unix::pipe::Receiver,
    pipes: [PathBuf; 2],
    open: Option<std::fs::File>,
}

#[cfg(unix)]
impl Held {
    fn new(home: &Path) -> Self {
        let pipes = ["arrived", "gate"].map(|name| home.join(name));
        for pipe in &pipes {
            let made = std::process::Command::new("mkfifo").arg(pipe).status();
            assert!(made.unwrap().success());
        }
        let arrived = Self::hold(&pipes[0]);
        Self {
            arrived: tokio::net::unix::pipe::Receiver::from_file(arrived).unwrap(),
            pipes,
            open: None,
        }
    }

    /// Opens `pipe` at both ends, so neither end waits for the other.
    fn hold(pipe: &Path) -> std::fs::File {
        let mut both = std::fs::OpenOptions::new();
        both.read(true).write(true).open(pipe).unwrap()
    }

    /// Says it arrived, then waits until the gate is open, and stays so.
    fn script(&self) -> String {
        let [arrived, gate] = &self.pipes;
        format!("echo > '{}'; : < '{}'", arrived.display(), gate.display())
    }

    /// Waits until `count` arrived.
    async fn arrived(&mut self, count: usize) {
        use tokio::io::AsyncReadExt as _;
        let mut lines = vec![0; count];
        let all = self.arrived.read_exact(&mut lines);
        tokio::time::timeout(TRIPWIRE, all)
            .await
            .expect("fewer git commands run at once")
            .unwrap();
    }

    fn open(&mut self) {
        self.open = Some(Self::hold(&self.pipes[1]));
    }

    /// Gives `repository` an `origin` that answers once the gate is open.
    fn origin(&self, repository: &Path, home: &Path) {
        let serve = home.join("serve");
        executable(
            &serve,
            &format!("{}; exec git-upload-pack \"$@\"", self.script()),
        );
        let origin = folder_of_repositories(&home.join("remotes"), &["origin"], &[]);
        let origin = origin.join("origin");
        git(repository, &["remote", "add", "origin", path_str(&origin)]);
        git(
            repository,
            &["config", "remote.origin.uploadpack", path_str(&serve)],
        );
    }
}

// Covers: every repository asks its remote at once, more than check out at
// once: each answers only when all were asked. Otherwise one limit for all
// leaves the last ones no time, or the limits add up to minutes.
// Owner: session worktrees (a folder of repositories).
#[cfg(unix)]
#[tokio::test]
async fn every_repository_fetches_at_once() {
    let home = TempDir::new().unwrap();
    let names: Vec<String> = (0..=CHECKOUTS_AT_ONCE).map(|ix| format!("r{ix}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let workspace = folder_of_repositories(home.path(), &names, &[]);
    let mut held = Held::new(home.path());
    held.origin(&workspace.join(names[0]), home.path());
    for name in &names[1..] {
        let config = |of: &str| workspace.join(of).join(".git/config");
        std::fs::copy(config(names[0]), config(name)).unwrap();
    }
    let root = home.path().join("worktrees");
    let repos: Vec<_> = names.iter().map(PathBuf::from).collect();
    let stopping = CancellationToken::new();

    let (added, ()) = tokio::join!(
        add_repos(
            &root,
            &workspace,
            &repos,
            Start::Remote,
            Allowed::All,
            &stopping
        ),
        async {
            held.arrived(repos.len()).await;
            held.open();
        }
    );

    let started: Vec<_> = added
        .unwrap()
        .repos
        .into_iter()
        .map(|repo| repo.started)
        .collect();
    assert_eq!(
        started,
        vec![Started::Remote("origin/main".to_owned()); repos.len()]
    );
}

// Covers: a repository git can't read, or the daemon's stop, ends the wait
// for a remote that never answers. Otherwise each takes up to 30 seconds.
// Owner: session worktrees (a folder of repositories).
#[cfg(unix)]
#[tokio::test]
async fn a_failure_or_a_stop_does_not_wait_for_the_fetches() {
    let mut ended = Vec::new();
    for stops in [false, true] {
        let home = TempDir::new().unwrap();
        let workspace = folder_of_repositories(home.path(), &["slow", "bad"], &[]);
        let mut held = Held::new(home.path());
        held.origin(&workspace.join("slow"), home.path());
        if !stops {
            std::fs::remove_dir_all(workspace.join("bad/.git")).unwrap();
            std::fs::write(workspace.join("bad/.git"), "gitdir: /nowhere").unwrap();
        }
        let root = home.path().join("worktrees");
        let repos = [PathBuf::from("slow"), PathBuf::from("bad")];
        let stopping = CancellationToken::new();
        let adding = add_repos(
            &root,
            &workspace,
            &repos,
            Start::Remote,
            Allowed::All,
            &stopping,
        );
        let (refused, ()) = tokio::join!(tokio::time::timeout(TRIPWIRE, adding), async {
            if stops {
                held.arrived(1).await;
                stopping.cancel();
            }
        });
        ended.push((
            match refused.expect("it waited for the remote") {
                // Which of the two depends on git's version.
                Err(
                    WorktreeError::NotARepository(at) | WorktreeError::Git { repository: at, .. },
                ) => at == workspace.join("bad"),
                Err(WorktreeError::Stopping) => stops,
                _ => false,
            },
            root.exists(),
        ));
    }
    assert_eq!(ended, [(true, false), (true, false)]);
}

// Covers: when the daemon begins to stop with checkouts under way, the rest
// don't start, those under way go once they end, and the session is refused
// as the daemon stops, not opened with some repositories missing.
// Owner: session worktrees (a folder of repositories).
#[cfg(unix)]
#[tokio::test]
async fn a_stop_amid_the_checkouts_undoes_them() {
    let home = TempDir::new().unwrap();
    let names: Vec<String> = (0..=CHECKOUTS_AT_ONCE).map(|ix| format!("r{ix}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let workspace = folder_of_repositories(home.path(), &names, &[]);
    let mut held = Held::new(home.path());
    for name in &names {
        post_checkout(&workspace.join(name), &held.script());
    }
    let root = home.path().join("worktrees");
    let repos: Vec<_> = names.iter().map(PathBuf::from).collect();
    let stopping = CancellationToken::new();

    let (refused, ()) = tokio::join!(
        add_repos(
            &root,
            &workspace,
            &repos,
            Start::Head,
            Allowed::All,
            &stopping
        ),
        async {
            held.arrived(CHECKOUTS_AT_ONCE).await;
            stopping.cancel();
            held.open();
        }
    );

    let branches = names
        .iter()
        .map(|name| git(&workspace.join(name), &["branch", "--list", "rho/*"]));
    assert_eq!(
        (
            matches!(refused, Err(WorktreeError::Stopping)),
            std::fs::read_dir(&root).unwrap().count(),
            branches.collect::<String>(),
        ),
        (true, 0, String::new()),
        "{refused:?}"
    );
}

// Covers: two of the repositories a folder holds that are checkouts of one
// repository, a clone and a worktree of it, are found as such, whichever
// is named first; repositories of their own are not. Otherwise a worktree
// of each makes the same branch in that repository, and the second fails.
// Owner: session worktrees (a folder of repositories).
#[tokio::test]
async fn two_checkouts_of_one_repository_are_found() {
    let home = TempDir::new().unwrap();
    let workspace = folder_of_repositories(home.path(), &["rho", "api"], &[]);
    git(
        &workspace.join("rho"),
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feature",
            "../rho-feature",
        ],
    );
    let folders = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();

    let found = (
        same_repository(&workspace, &folders(&["api", "rho", "rho-feature"]))
            .await
            .unwrap(),
        same_repository(&workspace, &folders(&["rho-feature", "api"]))
            .await
            .unwrap(),
    );

    assert_eq!(
        found,
        (
            Some((PathBuf::from("rho"), PathBuf::from("rho-feature"))),
            None
        )
    );
}
