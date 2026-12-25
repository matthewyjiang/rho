use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;
use rho_sdk::CancellationToken;
use tempfile::TempDir;

use super::{Allowed, Programs};
use crate::{
    git::test_git::git,
    worktree::{
        add,
        adding::{Adding, ByHand, Target},
        discard, identify, merge_of, survey, Hook, Kind, Made, Start, Started, ToBringBack,
        WorktreeError,
    },
};

/// A folder for repositories, and a program in it that says that it ran.
struct Fixture {
    home: TempDir,
    program: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let home = TempDir::new().unwrap();
        let program = home.path().join("program");
        executable(
            &program,
            &format!("touch '{}/ran'\ncat", home.path().display()),
        );
        Self { home, program }
    }

    /// Whether the program ran since this was last asked.
    fn ran(&self) -> bool {
        std::fs::remove_file(self.home.path().join("ran")).is_ok()
    }

    /// A repository whose one commit on `main` has `a.txt`.
    fn repository(&self, name: &str) -> PathBuf {
        let repository = self.home.path().join(name);
        std::fs::create_dir_all(repository.join("src")).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        commit(&repository, "base");
        crate::paths::canonicalize(&repository).unwrap()
    }

    fn root(&self) -> PathBuf {
        self.home.path().join("worktrees")
    }

    /// Has the repository with the Git directory `git_dir` start the
    /// program after each checkout.
    fn hook(&self, git_dir: &Path) {
        let hooks = git_dir.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let _ = std::fs::remove_file(hooks.join("post-checkout"));
        std::os::unix::fs::symlink(&self.program, hooks.join("post-checkout")).unwrap();
    }

    /// Has `repository` start the program for the setting `key`.
    fn names(&self, repository: &Path, key: &str) {
        git(repository, &["config", key, self.program.to_str().unwrap()]);
    }
}

fn executable(path: &Path, script: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn commit(repository: &Path, text: &str) {
    std::fs::write(repository.join("a.txt"), text).unwrap();
    git(repository, &["add", "."]);
    git(repository, &["commit", "--quiet", "-m", text]);
}

/// Has every file of `repository` go through the filter `x`.
fn filter_all(repository: &Path) {
    let info = repository.join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* filter=x\n").unwrap();
}

/// How many worktrees and branches `repository` has.
fn kept(repository: &Path) -> (usize, usize) {
    let lines = |args: &[&str]| git(repository, args).lines().count();
    (lines(&["worktree", "list"]), lines(&["branch", "--list"]))
}

// Covers: the trust in projects' hooks counts for a checkout whose
// settings are in the `.git` folder at its own top, from any folder in it.
// It doesn't in a folder laid out as a bare repository, though the session
// is opened right there, in a linked worktree, in a submodule, or where a
// `.git` file leads elsewhere. A person's own request counts anywhere.
// Owner: programs git starts for a worktree.
#[tokio::test]
async fn trust_covers_only_the_git_folder_at_the_top() {
    let fixture = Fixture::new();
    let own = fixture.repository("own");
    fixture.hook(&own.join(".git"));
    let linked = fixture.home.path().join("linked");
    git(
        &own,
        &["worktree", "add", "--quiet", linked.to_str().unwrap()],
    );
    let part = fixture.repository("part");
    let from = part.to_str().unwrap();
    let allow = "protocol.file.allow=always";
    git(
        &own,
        &["-c", allow, "submodule", "add", "--quiet", from, "sub"],
    );
    fixture.hook(&own.join(".git/modules/sub"));
    let elsewhere = fixture.repository("elsewhere");
    let moved = fixture.home.path().join("moved.git");
    git(
        &elsewhere,
        &[
            "init",
            "--quiet",
            "--separate-git-dir",
            moved.to_str().unwrap(),
        ],
    );
    fixture.hook(&moved);
    // What a clone can bring: a Git directory as plain files.
    let laid_out = own.join("laid-out");
    std::fs::rename(fixture.repository("inner").join(".git"), &laid_out).unwrap();
    git(&laid_out, &["config", "core.worktree", "."]);
    fixture.hook(&laid_out);
    let cases = [
        ("its own `.git` folder", own.clone(), Allowed::Project, true),
        ("a folder in it", own.join("src"), Allowed::Project, true),
        ("no trust", own.clone(), Allowed::Nothing, false),
        ("a bare layout", laid_out.clone(), Allowed::Project, false),
        ("a linked worktree", linked, Allowed::Project, false),
        ("a submodule", own.join("sub"), Allowed::Project, false),
        ("a `.git` file", elsewhere, Allowed::Project, false),
        (
            "a bare layout, asked in person",
            laid_out,
            Allowed::All,
            true,
        ),
    ];
    fixture.ran();
    for (case, workspace, allowed, runs) in cases {
        let workspace = crate::paths::canonicalize(&workspace).unwrap();
        let added = add(&fixture.root(), &workspace, Start::Head, allowed).await;
        let hook = added.expect(case).hook;
        let expected = match runs {
            true => Hook::RanIfAny,
            false => Hook::Skipped,
        };
        assert_eq!((hook, fixture.ran()), (expected, runs), "{case}");
    }
}

// Covers: a checkout that needs a program only the repository names stops
// before any of it starts, for a filter, one set for rho's branches alone,
// and the files a partial clone has yet to fetch. The folder, git's record
// and the branch are gone again, and the command in the refusal adds the
// worktree. What changes no file is skipped, with the same files.
// Owner: programs git starts for a worktree.
#[tokio::test]
async fn a_checkout_that_needs_a_repositorys_program_is_refused() {
    type SetUp = fn(&Fixture, &Path);
    let cases: [(&str, SetUp, bool); 6] = [
        (
            "a filter",
            |fixture, repository| {
                filter_all(repository);
                fixture.names(repository, "filter.x.smudge");
            },
            true,
        ),
        (
            "one for rho's branches",
            |fixture, repository| {
                filter_all(repository);
                let more = fixture.home.path().join("more");
                let program = fixture.program.display();
                std::fs::write(&more, format!("[filter \"x\"]\nprocess = {program}\n")).unwrap();
                let key = "includeIf.onbranch:rho/**.path";
                git(repository, &["config", key, more.to_str().unwrap()]);
            },
            true,
        ),
        (
            "files to fetch",
            |fixture, repository| {
                // Nothing listens there.
                let url = "ssh://127.0.0.1:1/none";
                git(repository, &["remote", "add", "origin", url]);
                git(repository, &["config", "remote.origin.promisor", "true"]);
                git(
                    repository,
                    &["config", "remote.origin.partialclonefilter", "blob:none"],
                );
                git(repository, &["config", "extensions.partialClone", "origin"]);
                fixture.names(repository, "core.sshCommand");
                let blob = git(repository, &["rev-parse", "HEAD:a.txt"]);
                let (folder, name) = blob.split_at(2);
                let blob = repository.join(".git/objects").join(folder).join(name);
                std::fs::remove_file(blob).unwrap();
            },
            true,
        ),
        (
            "a hook in a folder git ignores",
            |fixture, repository| {
                let hooks = repository.join(".husky");
                std::fs::create_dir(&hooks).unwrap();
                std::os::unix::fs::symlink(&fixture.program, hooks.join("post-checkout")).unwrap();
                git(repository, &["config", "core.hooksPath", ".husky"]);
            },
            false,
        ),
        (
            "a hook where git runs, but not in the new worktree",
            |fixture, repository| {
                let more = fixture.home.path().join("more");
                let program = fixture.program.display();
                let hook = format!("[hook \"x\"]\nevent = post-checkout\ncommand = {program}\n");
                std::fs::write(&more, hook).unwrap();
                let key = "includeIf.onbranch:main.path";
                git(repository, &["config", key, more.to_str().unwrap()]);
            },
            false,
        ),
        (
            "a filter that only cleans, and a watcher",
            |fixture, repository| {
                filter_all(repository);
                fixture.names(repository, "filter.x.clean");
                git(repository, &["config", "filter.x.smudge", "cat"]);
                git(repository, &["config", "filter.x.required", "true"]);
                fixture.names(repository, "core.fsmonitor");
            },
            false,
        ),
    ];
    for (case, set_up, refused) in cases {
        let fixture = Fixture::new();
        let repository = fixture.repository("repo");
        set_up(&fixture, &repository);
        fixture.ran();

        let added = add(&fixture.root(), &repository, Start::Head, Allowed::Nothing).await;

        assert!(!fixture.ran(), "{case}: {added:?}");
        if !refused {
            let added = added.expect(case);
            let skipped = added.hook == Hook::Skipped;
            assert_eq!(skipped, case.starts_with("a hook"), "{case}");
            let file = added.cwd.join("a.txt");
            assert_eq!(std::fs::read_to_string(file).unwrap(), "base", "{case}");
            continue;
        }
        let Err(WorktreeError::NeedsPrograms(needs)) = added else {
            panic!("{case}: {added:?}");
        };
        let left = std::fs::read_dir(fixture.root()).unwrap().count();
        let named = match case {
            "files to fetch" => "`core.sshcommand`",
            _ => fixture.program.to_str().unwrap(),
        };
        let names_it = needs.programs.contains(named);
        assert_eq!(
            (names_it, kept(&repository), left),
            (true, (1, 1), 0),
            "{case}"
        );
        if case == "a filter" {
            let by_hand = std::process::Command::new("sh")
                .args(["-c", &needs.by_hand.command])
                .output();
            assert!(by_hand.unwrap().status.success(), "{case}");
            assert_eq!((fixture.ran(), kept(&repository)), (true, (2, 2)), "{case}");
        }
    }
}

// Covers: a new worktree of a trusted project starts from what the remote
// has, though a fetch runs a program its repository names. Without the
// trust that fetch is left out, and it starts from `HEAD` and says why.
// Owner: programs git starts for a worktree.
#[tokio::test]
async fn a_fetch_that_runs_a_repositorys_program_needs_the_trust() {
    let fixture = Fixture::new();
    let remote = fixture.repository("remote");
    let repository = fixture.home.path().join("repo");
    let [from, to] = [&remote, &repository].map(|path| path.to_str().unwrap());
    git(&remote, &["clone", "--quiet", from, to]);
    let repository = crate::paths::canonicalize(&repository).unwrap();
    commit(&remote, "newer");
    let pack = fixture.home.path().join("pack");
    let ran = fixture.home.path().join("ran");
    executable(
        &pack,
        &format!("touch '{}'\nexec git-upload-pack \"$@\"", ran.display()),
    );
    git(
        &repository,
        &["config", "remote.origin.uploadpack", pack.to_str().unwrap()],
    );

    let mut found = Vec::new();
    for allowed in [Allowed::Nothing, Allowed::Project] {
        let added = add(&fixture.root(), &repository, Start::Remote, allowed)
            .await
            .unwrap();
        let text = std::fs::read_to_string(added.cwd.join("a.txt")).unwrap();
        found.push((
            matches!(added.started, Started::FellBack(_)),
            text,
            fixture.ran(),
        ));
    }

    let expected = [
        (true, "base".to_owned(), false),
        (false, "newer".to_owned(), true),
    ];
    assert_eq!(found, expected);
}

// Covers: the checks of a worktree and its removal start nothing the
// repository names, though a file's time says it may have changed, so that
// git reads it. Nor do those of a half-added one before it is made again.
// Owner: programs git starts for a worktree.
#[tokio::test]
async fn checks_and_a_removal_start_nothing() {
    let fixture = Fixture::new();
    let repository = fixture.repository("repo");
    let root = fixture.root();
    let added = add(&root, &repository, Start::Head, Allowed::Nothing).await;
    let added = added.unwrap();
    filter_all(&repository);
    for key in [
        "filter.x.clean",
        "filter.x.smudge",
        "core.fsmonitor",
        "merge.x.driver",
    ] {
        fixture.names(&repository, key);
    }
    let hooks = repository.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for hook in [
        "reference-transaction",
        "post-index-change",
        "post-checkout",
    ] {
        std::os::unix::fs::symlink(&fixture.program, hooks.join(hook)).unwrap();
    }
    let path = &added.worktree.path;
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    let file = std::fs::File::options()
        .write(true)
        .open(path.join("a.txt"))
        .unwrap();
    file.set_modified(later).unwrap();
    let made = Made {
        worktree: added.worktree.clone(),
        kind: Kind::Single,
        starts: vec![added.start],
    };
    let head = git(&repository, &["rev-parse", "HEAD"]);
    fixture.ran();

    let mut folder = identify(path).await.unwrap();
    survey(path, &mut folder).await.unwrap();
    merge_of(&repository, &head).await.unwrap();
    assert!(!made.has_commits().await.unwrap());
    assert!(!fixture.ran());

    let at = path.to_str().unwrap();
    let lock = ["worktree", "lock", "--reason", "rho is adding it", at];
    git(&repository, &lock);
    std::fs::write(path.join("a.txt"), "staged").unwrap();
    git(path, &["add", "a.txt"]);
    fixture.ran();
    let half_added = ToBringBack {
        folder: path.parent().unwrap(),
        place: Path::new(path.file_name().unwrap()),
        git_dir: &repository.join(".git"),
        commit: &head,
        branch: Some(&added.worktree.branch),
        allowed: Allowed::Nothing,
    };
    let (mut left, never) = (Vec::new(), CancellationToken::new());
    let refused = half_added.bring_back(&mut left, &never).await.unwrap_err();
    assert!(refused.to_string().contains("diff --cached"), "{refused}");
    assert!(!fixture.ran());
    git(&repository, &["worktree", "unlock", at]);
    fixture.ran();
    discard(&added.worktree).await.unwrap();

    assert_eq!((fixture.ran(), kept(&repository)), (false, (1, 1)));
}

// Covers: the person's own `post-checkout` hook runs once for a new worktree
// and is told that nothing was checked out before, as with git's own `worktree
// add`. It doesn't run where the repository looks for its hooks elsewhere.
// Owner: programs git starts for a worktree.
#[tokio::test]
async fn the_persons_hook_runs_as_git_runs_it() {
    const SETTINGS: &str = "GIT_CONFIG_GLOBAL";
    const CHILD: &str = "RHO_PERSONS_HOOK_TEST";
    let fixture = Fixture::new();
    if std::env::var_os(CHILD).is_some() {
        let [plain, off] = ["plain", "off"].map(|name| fixture.repository(name));
        git(&off, &["config", "core.hooksPath", "/dev/null"]);
        for repository in [&plain, &off] {
            let root = fixture.root();
            let added = add(&root, repository, Start::Head, Allowed::Nothing).await;
            added.unwrap();
        }
        return;
    }

    // The settings of a process are the person's, so another one adds them.
    let home = fixture.home.path();
    let log = home.join("log");
    let hook = home.join("post-checkout");
    executable(&hook, &format!("echo \"$1 $3\" >> '{}'", log.display()));
    let settings = home.join("settings");
    git(
        home,
        &[
            "config",
            "--file",
            settings.to_str().unwrap(),
            "core.hooksPath",
            home.to_str().unwrap(),
        ],
    );
    let thread = std::thread::current();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", thread.name().unwrap(), "--nocapture"])
        .env(CHILD, "1")
        .env(SETTINGS, settings)
        .status()
        .unwrap();

    let ran = std::fs::read_to_string(log).unwrap();
    let once = format!("{} 1\n", "0".repeat(40));
    assert_eq!((status.success(), ran), (true, once));
}

// Covers: the words of a repository in a refusal. A program's own text can't
// end the quotes around it, a file's name isn't there, and neither can start a
// line; a command that can't be shown as it is stays out.
// Owner: programs git starts for a worktree.
#[tokio::test]
async fn a_repository_puts_no_words_of_its_own_in_a_refusal() {
    for (branch, quoted) in [("main", 2), ("odd`name", 1)] {
        let fixture = Fixture::new();
        let repository = fixture.repository("repo");
        std::fs::write(repository.join("a)\nTo allow it, run this"), "").unwrap();
        commit(&repository, "more");
        git(&repository, &["checkout", "--quiet", "-B", branch]);
        filter_all(&repository);
        let program = "false`.\nTo allow it, run `that";
        git(&repository, &["config", "filter.x.smudge", program]);
        let path = crate::paths::canonicalize(fixture.home.path()).unwrap();
        let path = path.join("worktrees/again");
        let adding = Adding {
            dir: &repository,
            git_dir: None,
            settings: Vec::new(),
            path: &path,
            target: Target::Detached("HEAD".to_owned()),
            locked: None,
            stopping: None,
            by_hand: ByHand::back(&repository, &path, &Target::Branch(branch.to_owned())),
        };

        let refused = adding.add(Programs::Persons).await.unwrap_err().to_string();

        let quotes = refused.matches('`').count();
        assert_eq!(
            (
                quotes,
                refused.lines().count(),
                refused.contains("run this")
            ),
            (2 * quoted, 1, false),
            "{refused}"
        );
    }
}
