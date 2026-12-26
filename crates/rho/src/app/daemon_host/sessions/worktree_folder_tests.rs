use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    SessionWorktree, WorktreeContents, WorktreeDeleteOutcome, WorktreeDeletion, WorktreeFolder,
    WorktreeHead, WorktreeRefusal, WorktreeToDelete,
};
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::{
            jobs::{unix_now, JobId, JobRegistry, JobStore, RemovedWorktree},
            sessions::{
                grant::OpenWith,
                reopen::FirstTurn,
                test_sessions::{files, isolated_delete_home},
                unattended::SavedOpening,
                Pass, Prune,
            },
        },
        pull_requests::ScriptedForge,
    },
    caller_context::{CallerContext, Scope},
    git::test_git::git,
    permission::PermissionMode,
    workspace::{ProjectTrust, ProjectTrusts},
    worktree::{Aside, Kind, Made, Placed},
};

const NAME: &str = "shop-1a2b3c4d";
const BRANCH: &str = "rho/shop-1a2b3c4d";
/// Where each repository is in the shop, and its worktree in the folder. One
/// is deeper than the others.
const PLACES: [&str; 3] = ["api", "libs/auth", "web"];

/// What a client sends to open a session in `cwd`.
fn new_session_in(cwd: &Path) -> rho_protocol::SessionNewQuery {
    let params = rho_protocol::SessionNewParams {
        cwd: cwd.to_path_buf(),
        environment: Default::default(),
        agent: None,
        setup: Default::default(),
        parent: None,
        grant: None,
        worktree: false,
    };
    rho_protocol::SessionNewQuery::new(params, /*runtime*/ None)
}

/// Three repositories in a folder that is none, and a folder of the worktree
/// directory with a worktree of each on one new branch.
struct Shop {
    home: TempDir,
    root: PathBuf,
    shop: PathBuf,
    folder: PathBuf,
    sessions: Arc<Sessions>,
}

impl Shop {
    /// With a session the folder was added for.
    fn new() -> Self {
        let shop = Self::unowned();
        let worktree = SessionWorktree {
            branch: BRANCH.to_owned(),
            path: shop.folder.clone(),
            origin: shop.shop.clone(),
        };
        let session = rho_sdk::SessionId::new();
        let record = JobRecord {
            worktree: Some(worktree),
            ..JobRecord::new_session(JobId::generate(), shop.folder.clone(), session)
        };
        shop.sessions.jobs.register(record).unwrap();
        shop
    }

    /// Unused for days, with no session.
    fn unowned() -> Self {
        let home = TempDir::new().unwrap();
        let root = crate::paths::canonicalize(home.path()).unwrap();
        let shop = Self {
            sessions: daemon(&home),
            home,
            shop: root.join("shop"),
            folder: root.join("worktrees").join(NAME),
            root,
        };
        for place in PLACES {
            let repository = shop.repository(place);
            std::fs::create_dir_all(&repository).unwrap();
            git(&repository, &["init", "--quiet", "--initial-branch=main"]);
            git(&repository, &["config", "core.autocrlf", "false"]);
            std::fs::write(repository.join(".gitignore"), "ignored/\n").unwrap();
            for name in ["one.txt", "two.txt"] {
                std::fs::write(repository.join(name), format!("{name} of {place}\n")).unwrap();
            }
            git(&repository, &["add", "."]);
            git(&repository, &["commit", "--quiet", "-m", "base"]);
            shop.add(place, place, &["-b", BRANCH]);
        }
        shop
    }

    fn repository(&self, place: &str) -> PathBuf {
        self.shop.join(place)
    }

    fn at(&self, place: &str) -> PathBuf {
        self.folder.join(place)
    }

    /// Adds a worktree of `repository` at `place` as `git worktree add` does.
    fn add(&self, repository: &str, place: &str, head: &[&str]) -> PathBuf {
        let at = self.at(place);
        let path = at.to_str().unwrap();
        let add = ["worktree", "add", "--quiet"];
        let args = [&add[..], head, &[path]].concat();
        git(&self.repository(repository), &args);
        unused_for_days(&at);
        at
    }

    /// The daemon that starts after this one ended.
    async fn restarted(&self) -> Arc<Sessions> {
        let sessions = daemon(&self.home);
        sessions.recover_worktree_deletes().await;
        sessions.sweep_deleted_worktrees().await;
        sessions
    }

    /// Runs `act` in a daemon that dies the `nth` time it gets to `step`.
    async fn dies_at<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        &self,
        step: Step,
        nth: usize,
        act: impl FnOnce(Arc<Sessions>) -> F,
    ) {
        let times = AtomicUsize::new(0);
        self.on_step(move |reached| {
            let dies = reached == step && times.fetch_add(1, Ordering::Relaxed) + 1 == nth;
            assert!(!dies, "the daemon dies here");
        });
        let died = tokio::spawn(act(Arc::clone(&self.sessions))).await;
        assert!(died.is_err(), "it never got to {step:?} {nth} times");
    }

    fn on_step(&self, act: impl Fn(Step) + Send + 'static) {
        *self.sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(act));
    }

    /// What is in the worktree directory, folders set aside too.
    fn folders(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root.join("worktrees"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// The worktrees git knows of each repository, and its branches.
    fn known(&self) -> BTreeMap<&'static str, (usize, String)> {
        let known = |place| {
            let repository = self.repository(place);
            let listed = git(&repository, &["worktree", "list", "--porcelain"]);
            let worktrees = listed.lines().filter(|line| line.starts_with("worktree "));
            let branches = git(&repository, &["for-each-ref", "refs/heads/"]);
            (place, (worktrees.count() - 1, branches))
        };
        PLACES.into_iter().map(known).collect()
    }
}

fn unused_for_days(at: &Path) {
    let admin = PathBuf::from(git(at, &["rev-parse", "--absolute-git-dir"]));
    let then = SystemTime::now() - Duration::from_secs(3 * 24 * 60 * 60);
    for file in ["HEAD", "logs/HEAD"] {
        let file = std::fs::File::options().write(true).open(admin.join(file));
        file.unwrap().set_modified(then).unwrap();
    }
}

fn daemon(home: &TempDir) -> Arc<Sessions> {
    // Else the daemon can't tell what is saved, and keeps every worktree.
    std::fs::create_dir_all(home.path().join("sessions/elsewhere")).unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    Sessions::new(jobs, home.path(), ScriptedForge::new())
}

fn job(sessions: &Sessions) -> JobRecord {
    sessions.jobs.list().remove(0)
}

fn commit(worktree: &Path, name: &str) -> String {
    std::fs::write(worktree.join(name), format!("{name}\n")).unwrap();
    git(worktree, &["add", name]);
    git(worktree, &["commit", "--quiet", "-m", name]);
    git(worktree, &["rev-parse", "HEAD"])
}

async fn listed(sessions: &Sessions) -> WorktreeFolder {
    let folders = sessions.list_worktree_folders(/*measure*/ false).await;
    let mut folders = folders.unwrap();
    assert_eq!(folders.len(), 1, "{folders:?}");
    folders.remove(0)
}

/// What the list says deleting the folder loses, and the `seen` it gives.
async fn allowed(sessions: &Sessions) -> (WorktreeLoss, String) {
    match listed(sessions).await.deletion {
        WorktreeDeletion::Allowed { loss, seen } => (loss, seen),
        other => panic!("{other:?}"),
    }
}

async fn delete(sessions: &Sessions, seen: String) -> WorktreeDeleteOutcome {
    let asked = vec![WorktreeToDelete::new(NAME.to_owned(), seen)];
    let mut results = sessions.delete_worktree_folders(asked).await.unwrap();
    results.remove(0).outcome
}

async fn reopen(sessions: &Sessions) -> Result<Restored, String> {
    reopen_in(sessions, PermissionMode::Supervised).await
}

/// Opens the session again, which was last in `mode`.
async fn reopen_in(sessions: &Sessions, mode: PermissionMode) -> Result<Restored, String> {
    let mut record = job(sessions);
    let setup = rho_protocol::SessionSetup::default();
    let opening = SavedOpening::of_setup(&setup, ProjectTrusts::UNTRUSTED, mode);
    record.opening = Some(opening);
    let trust = ProjectTrust::Untrusted;
    let restored = sessions.restore_worktree(&mut record, Restore::Turns, trust);
    restored.await.map_err(|error| error.message)
}

fn within(path: &str, why: WorktreeInFolderVerdict) -> WorktreeVerdict {
    WorktreeVerdict::InWorktree {
        path: path.into(),
        why,
    }
}

fn failed_within() -> WorktreeInFolderVerdict {
    WorktreeInFolderVerdict::Failed {
        error: String::new(),
    }
}

/// `verdict` without the words of a failure.
fn wordless(verdict: WorktreeVerdict) -> WorktreeVerdict {
    match verdict {
        WorktreeVerdict::Failed { .. } => WorktreeVerdict::Failed {
            error: String::new(),
        },
        WorktreeVerdict::InWorktree {
            path,
            why: WorktreeInFolderVerdict::Failed { .. },
        } => within(path.to_str().unwrap(), failed_within()),
        other => other,
    }
}

// Covers: a folder of worktrees goes, whole, only when every worktree in it
// is clean, merged and unlocked, one added later by hand included, and
// nothing else is in it: neither a loose file nor a repository of its own.
// Else all of it stays as it was, and the report says what keeps it. The
// same with and without a session; build output in a read-only folder goes
// with it.
// Owner: daemon worktree cleanup (folders of worktrees).
#[tokio::test]
async fn a_folder_goes_only_when_all_in_it_may() {
    type Edit = fn(&Shop);
    let failed = || WorktreeVerdict::Failed {
        error: String::new(),
    };
    let unmerged = || WorktreeInFolderVerdict::Unmerged {
        base: "main".to_owned(),
    };
    let merged = || WorktreeVerdict::Merged {
        base: "main".to_owned(),
    };
    let cases: [(&str, Edit, WorktreeVerdict); 11] = [
        ("nothing", |_| {}, merged()),
        (
            "read-only build output",
            |shop| {
                let output = shop.at("api/ignored/output");
                std::fs::create_dir_all(&output).unwrap();
                std::fs::write(output.join("made"), "made").unwrap();
                let mut permissions = std::fs::metadata(&output).unwrap().permissions();
                permissions.set_readonly(true);
                std::fs::set_permissions(&output, permissions).unwrap();
            },
            merged(),
        ),
        (
            "one merged by a commit of its own",
            |shop| {
                commit(&shop.at("web"), "work.txt");
                let merge = ["merge", "--quiet", "--ff-only", BRANCH];
                git(&shop.repository("web"), &merge);
                unused_for_days(&shop.at("web"));
            },
            merged(),
        ),
        (
            "an edit",
            |shop| std::fs::write(shop.at("libs/auth/one.txt"), "edit").unwrap(),
            within("libs/auth", WorktreeInFolderVerdict::Dirty),
        ),
        (
            "a commit",
            |shop| {
                commit(&shop.at("web"), "work.txt");
                unused_for_days(&shop.at("web"));
            },
            within("web", unmerged()),
        ),
        (
            "a lock",
            |shop| {
                let at = shop.at("web");
                let lock = ["worktree", "lock", at.to_str().unwrap()];
                git(&shop.repository("web"), &lock);
            },
            within("web", WorktreeInFolderVerdict::Locked),
        ),
        (
            "a second worktree of one repository, added by hand",
            |shop| {
                let added = shop.add("api", "libs/api-2", &["--detach"]);
                std::fs::write(added.join("notes.txt"), "notes").unwrap();
            },
            within("libs/api-2", WorktreeInFolderVerdict::Dirty),
        ),
        (
            "a loose file",
            |shop| std::fs::write(shop.at("libs/notes.txt"), "notes").unwrap(),
            WorktreeVerdict::LooseFiles { files: 1 },
        ),
        (
            "a worktree whose repository is gone",
            |shop| std::fs::rename(shop.repository("web"), shop.root.join("moved")).unwrap(),
            within("web", failed_within()),
        ),
        (
            "a clone",
            |shop| {
                let from = shop.repository("api");
                let clone = ["clone", "--quiet", from.to_str().unwrap(), "libs/clone"];
                git(&shop.folder, &clone);
            },
            failed(),
        ),
        (
            "a worktree of a clone among ignored files",
            |shop| {
                let from = shop.repository("api");
                let clone = ["clone", "--quiet", from.to_str().unwrap(), "ignored/clone"];
                git(&shop.at("api"), &clone);
                let at = shop.at("extra");
                let add = ["worktree", "add", "--quiet", at.to_str().unwrap()];
                git(&shop.at("api/ignored/clone"), &add);
            },
            within("extra", failed_within()),
        ),
    ];
    let mut found = Vec::new();
    let mut wanted = Vec::new();
    for (case, edit, verdict) in cases {
        for owned in [true, false] {
            // A worktree rho can't read makes no folder of worktrees it
            // knows, and with no session it checks none.
            if !owned && case.contains("clone among") {
                continue;
            }
            let shop = match owned {
                true => Shop::new(),
                false => Shop::unowned(),
            };
            edit(&shop);
            let before = files(&shop.folder);
            let known = shop.known_there();
            // Rho removes none without a session on Windows.
            let verdict = match cfg!(windows) && !owned {
                true => failed(),
                false => verdict.clone(),
            };
            for prune in [Prune::DryRun, Prune::Now] {
                let pass = Pass {
                    prune,
                    measure: false,
                };
                let mut reports = shop.sessions.prune_worktrees(pass).await.unwrap();
                assert_eq!(reports.len(), 1, "{case}");
                let report = reports.remove(0);
                let gone = !shop.folder.exists();
                let after = match gone {
                    true => (shop.folders().len(), shop.known_there()),
                    false => {
                        assert_eq!(files(&shop.folder), before, "{case}");
                        (1, shop.known_there())
                    }
                };
                found.push((case, owned, prune, wordless(report.verdict), gone, after));
                let goes = verdict.removes() && prune == Prune::Now;
                let after = match goes {
                    true => (0, [0, 0, 0]),
                    false => (1, known),
                };
                wanted.push((case, owned, prune, verdict.clone(), goes, after));
            }
        }
    }
    assert_eq!(found, wanted);
}

impl Shop {
    /// How many worktrees each repository still in the shop has.
    fn known_there(&self) -> [usize; 3] {
        PLACES.map(|place| {
            let kept = self.repository(place).join(".git/worktrees");
            std::fs::read_dir(kept).map_or(0, Iterator::count)
        })
    }
}

// Covers: a process that works in the folder itself, or in one of its
// worktrees, keeps all of it.
// Owner: daemon worktree cleanup (folders of worktrees).
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
#[tokio::test]
async fn a_process_anywhere_in_a_folder_keeps_it() {
    for place in ["", "libs/auth"] {
        let shop = Shop::new();
        let mut process = std::process::Command::new("cat")
            .current_dir(shop.at(place))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();

        let refused = listed(&shop.sessions).await.deletion;
        drop(process.stdin.take());
        process.wait().unwrap();

        let why = WorktreeRefusal::Occupied;
        assert_eq!(refused, WorktreeDeletion::Refused { why }, "{place:?}");
    }
}

// Covers: the list says by repository where each worktree came from, what is
// checked out and what a delete loses of it, and how many files are beside
// them. Whatever changes after, in any of them, among them or beside them,
// keeps the folder until it is seen again; then exactly what was said goes,
// every branch stays, and the session gets each worktree back as it was
// checked out, one on no branch too.
// Owner: deleting a folder of worktrees.
#[tokio::test]
async fn a_delete_takes_what_was_listed_by_repository_and_all_come_back() {
    let shop = Shop::new();
    let ahead = commit(&shop.at("api"), "ahead.txt");
    std::fs::write(shop.at("libs/auth/one.txt"), "edit").unwrap();
    std::fs::write(shop.at("Makefile"), "all:").unwrap();
    git(&shop.at("web"), &["checkout", "--quiet", "--detach"]);
    let second = shop.add("api", "api-2", &["-b", "second"]);
    let web = git(&shop.at("web"), &["rev-parse", "HEAD"]);

    let folder = listed(&shop.sessions).await;

    let named = |name: &str| WorktreeHead::Branch {
        name: name.to_owned(),
    };
    let one = |path: &str, repository: &str, head, verdict| {
        let verdict = Some(verdict);
        WorktreeInFolder::new(path.into(), shop.repository(repository), head, verdict)
    };
    let main = || "main".to_owned();
    let unmerged = WorktreeInFolderVerdict::Unmerged { base: main() };
    let merged = || WorktreeInFolderVerdict::Merged { base: main() };
    let detached = WorktreeHead::Detached {
        commit: web.clone(),
    };
    assert_eq!(
        folder.contents,
        WorktreeContents::Worktrees {
            worktrees: vec![
                one("api", "api", named(BRANCH), unmerged.clone()),
                one("api-2", "api", named("second"), merged()),
                one(
                    "libs/auth",
                    "libs/auth",
                    named(BRANCH),
                    WorktreeInFolderVerdict::Dirty
                ),
                one("web", "web", detached, merged()),
            ],
            verdict: within("api", unmerged),
            stale: false,
        }
    );
    let lost = |path: &str, changed, commits| {
        let untracked = 0;
        let loss = WorktreeInFolderLoss::Worktree {
            changed,
            untracked,
            commits,
        };
        rho_protocol::WorktreeLossInFolder::new(path.into(), loss)
    };
    let (loss, mut seen) = allowed(&shop.sessions).await;
    assert_eq!(
        loss,
        WorktreeLoss::Worktrees {
            worktrees: vec![
                lost("api", 0, 1),
                lost("api-2", 0, 0),
                lost("libs/auth", 1, 0),
                lost("web", 0, 0),
            ],
            loose_files: 1,
        }
    );

    let edits: [&dyn Fn(); 4] = [
        &|| std::fs::write(shop.at("Makefile"), "none").unwrap(),
        &|| std::fs::write(shop.at("libs/auth/one.txt"), "again").unwrap(),
        &|| drop(shop.add("web", "web-2", &["--detach"])),
        &|| {
            let at = shop.at("web-2");
            let remove = ["worktree", "remove", at.to_str().unwrap()];
            git(&shop.repository("web"), &remove);
        },
    ];
    for (number, edit) in edits.iter().enumerate() {
        edit();
        let outcome = delete(&shop.sessions, seen.clone()).await;
        assert!(
            matches!(outcome, WorktreeDeleteOutcome::Changed { .. }),
            "{number}: {outcome:?}"
        );
        seen = allowed(&shop.sessions).await.1;
    }
    let before = shop.known();
    assert_eq!(
        delete(&shop.sessions, seen).await,
        WorktreeDeleteOutcome::Deleted
    );
    let after = shop.known();
    for (place, (_, branches)) in &before {
        assert_eq!(after[place], (0, branches.clone()), "{place}");
    }
    assert_eq!(shop.folders(), Vec::<String>::new());

    // A later daemon reads what is to come back from the job's file.
    let restarted = shop.restarted().await;
    assert_eq!(reopen(&restarted).await, Ok(Restored::OnBranch));
    let checked_out = |at: &Path| {
        let branch = git(at, &["branch", "--show-current"]);
        (branch, git(at, &["rev-parse", "HEAD"]))
    };
    assert_eq!(
        (
            checked_out(&shop.at("api")),
            checked_out(&second).0,
            checked_out(&shop.at("web")),
            std::fs::read_to_string(shop.at("libs/auth/one.txt")).unwrap(),
            job(&restarted).removed_worktree(),
        ),
        (
            (BRANCH.to_owned(), ahead),
            "second".to_owned(),
            (String::new(), web),
            "one.txt of libs/auth\n".to_owned(),
            None,
        )
    );
}

// Covers: whatever step a delete dies at, between two repositories too, the
// next daemon either has the folder back as it was, or finishes: nothing is
// left of it, git forgot every worktree, and the session gets all of them
// back.
// Owner: deleting a folder of worktrees (recovery at the daemon's start).
#[tokio::test]
async fn a_folder_delete_cut_short_at_any_step_recovers() {
    for (step, nth, put_back) in [
        (Step::Checked, 1, true),
        (Step::SetAside, 1, true),
        (Step::Deleted, 1, false),
        (Step::Recorded, 1, false),
        (Step::Forgotten, 1, false),
        (Step::Forgotten, 2, false),
        (Step::Forgotten, 3, false),
    ] {
        let case = format!("{step:?} {nth}");
        let shop = Shop::new();
        std::fs::write(shop.at("web/one.txt"), "edit").unwrap();
        std::fs::write(shop.at("notes.txt"), "notes").unwrap();
        let (_, seen) = allowed(&shop.sessions).await;
        let before = files(&shop.folder);
        let asked = seen.clone();
        shop.dies_at(step, nth, |sessions| async move {
            delete(&sessions, asked).await
        })
        .await;

        let restarted = shop.restarted().await;

        if put_back {
            assert_eq!(
                (files(&shop.folder), allowed(&restarted).await.1),
                (before, seen),
                "{case}"
            );
            assert_eq!(job(&restarted).removed_worktree(), None, "{case}");
            continue;
        }
        assert_eq!(
            (shop.folders(), shop.known_there()),
            (Vec::new(), [0, 0, 0]),
            "{case}"
        );
        assert_eq!(reopen(&restarted).await, Ok(Restored::OnBranch), "{case}");
        for place in PLACES {
            let branch = git(&shop.at(place), &["branch", "--show-current"]);
            assert_eq!(branch, BRANCH, "{case} {place}");
        }
    }
}

// Covers: when git can't forget the last worktree of a folder, those it
// forgot before are put back, with what was staged in them, and the folder
// stays as it was. When the daemon had died after the first, nothing can be:
// the folder then waits for a daemon that can finish.
// Owner: deleting a folder of worktrees (undoing it).
#[tokio::test]
async fn a_folder_git_does_not_wholly_forget_is_not_half_deleted() {
    let staged = |shop: &Shop| {
        std::fs::write(shop.at("api/one.txt"), "staged").unwrap();
        git(&shop.at("api"), &["add", "one.txt"]);
        std::fs::write(shop.at("api/one.txt"), "edited after").unwrap();
    };
    let lock = |repository: &Path, at: &Path, lock: &str| {
        git(repository, &["worktree", lock, at.to_str().unwrap()]);
    };
    let shop = Shop::new();
    staged(&shop);
    let (_, seen) = allowed(&shop.sessions).await;
    let before = (files(&shop.folder), shop.known());
    let (repository, at) = (shop.repository("web"), shop.at("web"));
    shop.on_step(move |step| {
        if step == Step::Recorded {
            lock(&repository, &at, "lock");
        }
    });

    let outcome = delete(&shop.sessions, seen.clone()).await;

    assert!(
        matches!(outcome, WorktreeDeleteOutcome::Failed { .. }),
        "{outcome:?}"
    );
    lock(&shop.repository("web"), &shop.at("web"), "unlock");
    let after = (files(&shop.folder), shop.known());
    assert_eq!(after, before);
    assert_eq!(allowed(&shop.sessions).await.1, seen);
    assert_eq!(job(&shop.sessions).removed_worktree(), None);

    let shop = Shop::new();
    staged(&shop);
    let (_, seen) = allowed(&shop.sessions).await;
    shop.dies_at(Step::Forgotten, 1, |sessions| async move {
        delete(&sessions, seen).await
    })
    .await;
    lock(&shop.repository("web"), &shop.at("web"), "lock");
    shop.restarted().await;
    let waits = (shop.folders().len(), shop.known_there());
    lock(&shop.repository("web"), &shop.at("web"), "unlock");
    let restarted = shop.restarted().await;

    // It put back the one it could forget.
    assert_eq!(waits, (1, [0, 1, 1]));
    assert_eq!((shop.folders().len(), shop.known_there()), (0, [0, 0, 0]));
    assert_eq!(reopen(&restarted).await, Ok(Restored::OnBranch));
}

/// Checks the branch of `web` out in a worktree outside the folder.
fn shared_elsewhere(shop: &Shop) {
    let at = shop.root.join("elsewhere");
    let add = ["worktree", "add", "--quiet", at.to_str().unwrap(), BRANCH];
    git(&shop.repository("web"), &add);
}

fn no_longer_shared(shop: &Shop) {
    let at = shop.root.join("elsewhere");
    let remove = ["worktree", "remove", at.to_str().unwrap()];
    git(&shop.repository("web"), &remove);
}

/// Leaves `web` as a git killed before it wrote the first file does.
fn half_added(shop: &Shop) {
    let at = shop.at("web");
    let path = at.to_str().unwrap();
    let repository = shop.repository("web");
    let add = ["worktree", "add", "--quiet", "--no-checkout", path, BRANCH];
    git(&repository, &add);
    let lock = ["worktree", "lock", "--reason", "rho is adding it", path];
    git(&repository, &lock);
}

// Covers: a git a killed daemon left at work on a checkout, which deletes
// what is at its place if it fails, keeps the next reopen from putting
// another there; once it ended the reopen goes through, and runs the
// repository's own hook.
// Owner: adding back a folder of worktrees.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
#[tokio::test]
async fn a_checkout_still_being_made_is_left_alone() {
    let shop = Shop::new();
    let (_, seen) = allowed(&shop.sessions).await;
    delete(&shop.sessions, seen).await;
    // Where husky has them: git finds those from the repository alone.
    let hook = shop.repository("web").join(".husky/post-checkout");
    std::fs::create_dir(hook.parent().unwrap()).unwrap();
    crate::executable::write_program(&hook, "#!/bin/sh\ntouch ../../hooked\n");
    git(
        &shop.repository("web"),
        &["config", "core.hooksPath", ".husky"],
    );
    half_added(&shop);
    // Stands for that git, which works in the checkout.
    let mut process = std::process::Command::new("cat")
        .current_dir(shop.at("web"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let before = files(&shop.at("web"));

    // Whose session may run it.
    let reopen = || reopen_in(&shop.sessions, PermissionMode::Bypass);
    let refused = reopen().await;
    let during = files(&shop.at("web"));
    drop(process.stdin.take());
    process.wait().unwrap();

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(during, before);
    assert_eq!(reopen().await, Ok(Restored::OnBranch));
    assert!(shop.root.join("worktrees/hooked").exists());
}

// Covers: commits made on no branch in a checkout that isn't back whole are
// kept and named, also once its folder was moved away, whether rho was adding
// it or git just has it. On a branch, they are in nobody's way.
// Owner: adding back a folder of worktrees.
#[tokio::test]
async fn commits_in_a_checkout_half_added_are_not_lost() {
    for adding in [true, false] {
        let shop = Shop::new();
        let (_, seen) = allowed(&shop.sessions).await;
        delete(&shop.sessions, seen).await;
        let kept = added_whole(&shop);
        let (repository, at) = (shop.repository("web"), shop.at("web"));
        let path = at.to_str().unwrap();
        std::fs::write(at.join("one.txt"), "work").unwrap();
        git(&at, &["commit", "--quiet", "--all", "-m", "work"]);
        let commit = git(&at, &["rev-parse", "HEAD"]);
        // All named too, as nobody would look for them.
        let own = ["refs/worktree/one", "refs/worktree/two"];
        for name in own {
            git(&at, &["update-ref", name, "HEAD"]);
        }
        if !adding {
            git(&repository, &["worktree", "unlock", path]);
            // Else it is there whole.
            std::fs::remove_file(kept.join("index")).unwrap();
        }

        let there = reopen(&shop.sessions).await.unwrap_err();
        std::fs::rename(&at, shop.root.join("moved")).unwrap();
        let moved = reopen(&shop.sessions).await.unwrap_err();
        for said in [there, moved] {
            let named = [commit.as_str(), own[0], own[1]].map(|one| said.contains(one));
            assert_eq!(named, [true; 3], "{adding}: {said}");
        }
        let listed = git(&repository, &["worktree", "list", "--porcelain"]);
        assert!(listed.contains(&commit), "{adding}");

        git(&repository, &["branch", "kept", &commit]);
        let record = kept.to_str().unwrap();
        for name in own {
            git(
                &repository,
                &["--git-dir", record, "update-ref", "-d", name],
            );
        }
        if !adding {
            let remove = ["worktree", "remove", "--force", "--force", path];
            git(&repository, &remove);
        }
        assert_eq!(reopen(&shop.sessions).await, Ok(Restored::OnBranch));
    }
}

// Covers: a half-added checkout whose branch moved since is kept, as what is
// staged may be someone's; what rho says to do, which works without the
// folder, brings the session back with the branch's newer commits.
// Owner: adding back a folder of worktrees.
#[tokio::test]
async fn a_half_added_checkout_whose_branch_moved_loses_nothing() {
    let shop = Shop::new();
    let (_, seen) = allowed(&shop.sessions).await;
    delete(&shop.sessions, seen).await;
    let kept = added_whole(&shop);
    let (repository, at) = (shop.repository("web"), shop.at("web"));
    git(&at, &["checkout", "--quiet", BRANCH]);
    std::fs::write(repository.join("newer.txt"), "newer").unwrap();
    git(&repository, &["add", "newer.txt"]);
    git(&repository, &["commit", "--quiet", "-m", "newer"]);
    let newer = git(&repository, &["rev-parse", "HEAD"]);
    let branch = format!("refs/heads/{BRANCH}");
    git(&repository, &["update-ref", &branch, &newer]);
    std::fs::rename(&at, shop.root.join("moved")).unwrap();

    let refused = reopen(&shop.sessions).await.unwrap_err();

    let record = kept.to_str().unwrap();
    let said = refused.replace('\\', "/");
    let reset = format!("--git-dir \"{record}\" reset`");
    assert!(said.contains(&reset), "{refused}");
    git(&repository, &["--git-dir", record, "reset", "--quiet"]);
    assert_eq!(reopen(&shop.sessions).await, Ok(Restored::OnBranch));
    let at_newer = git(&at, &["rev-parse", "HEAD"]);
    assert_eq!((at_newer, at.join("newer.txt").exists()), (newer, true));
}

/// Leaves `web` on no branch, with all its files, as a git killed in its hook
/// does. Returns what git keeps of it.
fn added_whole(shop: &Shop) -> PathBuf {
    let at = shop.at("web");
    let path = at.to_str().unwrap();
    let repository = shop.repository("web");
    let add = ["worktree", "add", "--quiet", "--detach", path];
    git(&repository, &add);
    let lock = ["worktree", "lock", "--reason", "rho is adding it", path];
    git(&repository, &lock);
    PathBuf::from(git(&at, &["rev-parse", "--absolute-git-dir"]))
}

// Covers: what only git's record of a half-added checkout has, or may have
// when git doesn't say, keeps that record, though its `HEAD` shows nothing;
// one git was killed in before it wrote `HEAD` is made again.
// Owner: adding back a folder of worktrees.
#[tokio::test]
async fn work_only_gits_record_of_a_half_added_checkout_has_is_not_lost() {
    type Act = fn(&Shop, &Path);
    let cases: &[(&str, Act, bool)] = &[
        (
            "a submodule's repository",
            |shop, kept| {
                let module = kept.join("modules/vendor");
                let clone = ["clone", "--quiet", "--bare", ".", module.to_str().unwrap()];
                git(&shop.repository("api"), &clone);
            },
            true,
        ),
        (
            "a rebase that has yet to replay a commit",
            |shop, _| {
                let at = shop.at("web");
                git(&at, &["commit", "--quiet", "--allow-empty", "-m", "work"]);
                let stop = "sequence.editor=echo break >";
                git(&at, &["-c", stop, "rebase", "--quiet", "-i", "main"]);
            },
            true,
        ),
        (
            "a merge not committed yet",
            |shop, kept| {
                let at = shop.at("web");
                let other = ["commit-tree", "-m", "other", "-p", "HEAD", "HEAD^{tree}"];
                let other = git(&at, &other);
                std::fs::write(at.join("one.txt"), "staged").unwrap();
                git(&at, &["add", "one.txt"]);
                std::fs::write(kept.join("MERGE_HEAD"), format!("{other}\n")).unwrap();
            },
            true,
        ),
        (
            "a ref of its own",
            |shop, _| {
                let own = ["update-ref", "refs/worktree/own", "HEAD"];
                git(&shop.at("web"), &own);
            },
            true,
        ),
        (
            "a staged change its files don't have",
            |shop, _| {
                let at = shop.at("web");
                let committed = std::fs::read(at.join("one.txt")).unwrap();
                std::fs::write(at.join("one.txt"), "staged").unwrap();
                git(&at, &["add", "one.txt"]);
                std::fs::write(at.join("one.txt"), committed).unwrap();
            },
            true,
        ),
        (
            "a submodule staged at another commit, which its settings hide",
            |shop, _| {
                let at = shop.at("web");
                let stage = || {
                    let submodule = format!("160000,{},vendor", git(&at, &["rev-parse", "HEAD"]));
                    git(&at, &["update-index", "--add", "--cacheinfo", &submodule]);
                };
                let settings = "[submodule \"vendor\"]\n\tpath = vendor\n\tignore = all\n";
                std::fs::write(at.join(".gitmodules"), settings).unwrap();
                git(&at, &["add", ".gitmodules"]);
                stage();
                git(&at, &["commit", "--quiet", "-m", "submodule"]);
                // What is checked out again, so nothing else is in the way.
                git(&at, &["branch", "--force", BRANCH]);
                stage();
            },
            true,
        ),
        (
            "a head that is no branch",
            |shop, _| {
                let at = shop.at("web");
                git(&at, &["update-ref", "refs/other/own", "HEAD"]);
                git(&at, &["symbolic-ref", "HEAD", "refs/other/own"]);
            },
            true,
        ),
        (
            "a head git can't read",
            |_, kept| std::fs::write(kept.join("HEAD"), "").unwrap(),
            true,
        ),
        (
            "no head yet",
            |_, kept| {
                std::fs::remove_file(kept.join("index")).unwrap();
                std::fs::remove_file(kept.join("HEAD")).unwrap();
            },
            false,
        ),
        // As older versions of git begin.
        (
            "a head without a commit yet",
            |_, kept| {
                std::fs::remove_file(kept.join("index")).unwrap();
                std::fs::write(kept.join("HEAD"), format!("{}\n", "0".repeat(40))).unwrap();
            },
            false,
        ),
    ];
    for &(case, act, stays) in cases {
        let shop = Shop::new();
        let (_, seen) = allowed(&shop.sessions).await;
        delete(&shop.sessions, seen).await;
        let kept = added_whole(&shop);
        act(&shop, &kept);
        let before = (files(&shop.at("web")), files(&kept));

        let opened = reopen(&shop.sessions).await;

        if !stays {
            assert_eq!(opened, Ok(Restored::OnBranch), "{case}");
            continue;
        }
        let refused = opened.expect_err(case);
        assert_eq!((files(&shop.at("web")), files(&kept)), before, "{case}");
        if kept.join("MERGE_HEAD").exists() {
            // A reset would end the merge, whose other side nothing else names.
            let said = [" diff --cached", " reset`"].map(|command| refused.contains(command));
            assert_eq!(said, [true, false], "{refused}");
        }
    }
}

// Covers: a checkout whose `post-checkout` hook failed is only taken away
// again when nobody can have worked in it while the hook ran.
// Owner: adding back a folder of worktrees.
#[cfg(unix)]
#[tokio::test]
async fn work_done_while_a_failing_hook_ran_is_not_lost() {
    for (case, during, stays) in [
        ("a file", "echo work > notes.txt", true),
        ("a commit", "git update-ref refs/worktree/own HEAD", true),
        ("nothing", ":", false),
    ] {
        let shop = Shop::new();
        let (_, seen) = allowed(&shop.sessions).await;
        delete(&shop.sessions, seen).await;
        let hook = shop.repository("web").join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        crate::executable::write_program(&hook, &format!("#!/bin/sh\n{during}\nexit 1\n"));

        // Only there does the repository's own hook run.
        let failed = reopen_in(&shop.sessions, PermissionMode::Bypass).await;

        assert!(failed.is_err(), "{case}");
        assert_eq!(shop.at("web").exists(), stays, "{case}");
        std::fs::remove_file(&hook).unwrap();
        let again = reopen_in(&shop.sessions, PermissionMode::Bypass).await;
        assert_eq!(again.is_err(), stays, "{case}: {again:?}");
    }
}

// Covers: a worktree whose repository is away is named in what a delete
// loses, since it doesn't come back; when it went away only while a delete
// that had not begun was cut short, the folder goes back whole.
// Owner: deleting a folder of worktrees.
#[tokio::test]
async fn a_worktree_whose_repository_is_away_is_not_dropped_unsaid() {
    let away = |shop: &Shop| {
        std::fs::rename(shop.repository("web"), shop.root.join("away")).unwrap();
    };
    let shop = Shop::new();
    away(&shop);

    let (loss, seen) = allowed(&shop.sessions).await;

    let WorktreeLoss::Worktrees {
        worktrees,
        loose_files,
    } = loss
    else {
        panic!("{loss:?}");
    };
    // Its `.git` file too.
    let left = WorktreeInFolderLoss::Leftover { files: 4 };
    let left = rho_protocol::WorktreeLossInFolder::new("web".into(), left);
    assert_eq!(
        (worktrees.len(), worktrees.last(), loose_files),
        (3, Some(&left), 0)
    );
    assert_eq!(
        delete(&shop.sessions, seen).await,
        WorktreeDeleteOutcome::Deleted
    );
    assert_eq!(reopen(&shop.sessions).await, Ok(Restored::OnBranch));
    let back = PLACES.map(|place| shop.at(place).exists());
    assert_eq!(back, [true, true, false]);

    let shop = Shop::new();
    let (_, seen) = allowed(&shop.sessions).await;
    let before = files(&shop.folder);
    shop.dies_at(Step::Deleted, 1, |sessions| async move {
        delete(&sessions, seen).await
    })
    .await;
    away(&shop);
    let restarted = shop.restarted().await;
    assert_eq!(files(&shop.folder), before);
    assert_eq!(job(&restarted).removed_worktree(), None);
}

// Covers: files a finished delete left are only ever deleted by a later
// daemon, never put back in the folder's place, also when they look like a
// folder whose delete had not begun: no removal is recorded, and the
// repositories they name are gone.
// Owner: deleting a folder of worktrees (recovery at the daemon's start).
#[tokio::test]
async fn what_a_finished_delete_left_never_comes_back() {
    let shop = Shop::new();
    for place in PLACES {
        let kept = shop.repository(place).join(".git/worktrees");
        std::fs::remove_dir_all(kept).unwrap();
    }
    let (loss, seen) = allowed(&shop.sessions).await;
    assert!(matches!(loss, WorktreeLoss::Leftover { .. }), "{loss:?}");
    // The daemon ends before it deletes any file.
    shop.sessions.stopping.cancel();
    let folder = shop.sessions.check_folder(&shop.folder, None).await.folder;
    let owner = job(&shop.sessions);
    let taken = shop
        .sessions
        .take_folder(&shop.folder, &folder.unwrap(), &seen, Some(&owner))
        .await;
    assert!(taken.is_ok());
    assert_eq!(shop.folders().len(), 1);

    let restarted = shop.restarted().await;

    assert_eq!(job(&restarted).removed_worktree(), None);
    assert_eq!(shop.folders(), Vec::<String>::new());
}

// Covers: a session whose worktrees can't all come back doesn't open, and
// neither does a fork of it or a new session there; what is back stays, work done in it
// since included, and once the cause is gone the next try brings the rest.
// The cause may be a repository that moved, a branch checked out elsewhere,
// files in the way, or a daemon that died, also in the middle of a checkout.
// Owner: adding back a folder of worktrees.
#[tokio::test]
async fn a_folder_comes_back_whole_or_the_session_stays_shut() {
    type Act = fn(&Shop);
    // As git leaves one it was killed in: locked by rho, some files there,
    // the index not written yet.
    let half: Act = |shop| {
        half_added(shop);
        let one = shop.repository("web").join("one.txt");
        std::fs::copy(one, shop.at("web/one.txt")).unwrap();
    };
    let half_edited: Act = |shop| {
        half_added(shop);
        std::fs::write(shop.at("web/one.txt"), "someone's work").unwrap();
        std::fs::create_dir_all(shop.at("web/empty/deep")).unwrap();
    };
    // Git's status says nothing of a file there.
    let half_with_notes: Act = |shop| {
        let repository = shop.repository("web");
        let base = git(&repository, &["rev-parse", "HEAD"]);
        git(&repository, &["checkout", "--quiet", BRANCH]);
        let submodule = format!("160000,{base},vendor");
        let add = ["update-index", "--add", "--cacheinfo", &submodule];
        git(&repository, &add);
        git(&repository, &["commit", "--quiet", "-m", "submodule"]);
        git(&repository, &["checkout", "--quiet", "main"]);
        half_added(shop);
        std::fs::create_dir_all(shop.at("web/empty/deep")).unwrap();
        std::fs::create_dir(shop.at("web/vendor")).unwrap();
        std::fs::write(shop.at("web/vendor/notes.txt"), "notes").unwrap();
    };
    let set_aside: Act = |shop| {
        // What was refused is untouched.
        assert!(shop.at("web/empty/deep").exists());
        std::fs::rename(shop.at("web"), shop.root.join("kept")).unwrap();
    };
    // What is in the way, whether the first try fails for it, and what takes
    // it out of the way.
    let cases: &[(&str, Act, bool, Act)] = &[
        (
            "moved",
            |shop| std::fs::rename(shop.repository("web"), shop.root.join("moved")).unwrap(),
            true,
            |shop| std::fs::rename(shop.root.join("moved"), shop.repository("web")).unwrap(),
        ),
        ("branch elsewhere", shared_elsewhere, true, no_longer_shared),
        ("cut short", half, false, |_| {}),
        (
            "a read cut short",
            |shop| std::fs::create_dir_all(shop.at("web/src/deep")).unwrap(),
            false,
            |_| {},
        ),
        ("cut short, and worked in", half_edited, true, set_aside),
        ("cut short, with notes", half_with_notes, true, set_aside),
        (
            "back, then moved by hand",
            |shop| {
                let at = shop.at("web");
                let add = ["worktree", "add", "--quiet", at.to_str().unwrap(), BRANCH];
                git(&shop.repository("web"), &add);
                std::fs::rename(at, shop.root.join("kept")).unwrap();
            },
            true,
            |shop| std::fs::rename(shop.root.join("kept"), shop.at("web")).unwrap(),
        ),
        // Taking the link away fails if anything behind it went.
        #[cfg(unix)]
        (
            "a link to the branch elsewhere",
            |shop| {
                shared_elsewhere(shop);
                std::os::unix::fs::symlink(shop.root.join("elsewhere"), shop.at("web")).unwrap();
            },
            true,
            |shop| {
                std::fs::remove_file(shop.at("web")).unwrap();
                no_longer_shared(shop);
            },
        ),
        ("nothing", |_| {}, false, |_| {}),
    ];
    for &(case, block, fails, unblock) in cases {
        let shop = Shop::new();
        let (_, seen) = allowed(&shop.sessions).await;
        assert_eq!(
            delete(&shop.sessions, seen).await,
            WorktreeDeleteOutcome::Deleted
        );
        // The first worktree comes back, then the daemon dies.
        shop.dies_at(Step::BroughtBack, 1, |sessions| async move {
            reopen(&sessions).await
        })
        .await;
        let sessions = shop.restarted().await;
        std::fs::write(shop.at("api/one.txt"), "done since").unwrap();
        block(&shop);
        let forked = sessions.refuse_half_back(&shop.at("api"));
        assert!(forked.is_err(), "{case}");
        let opened = sessions.open_new(new_session_in(&shop.at("api"))).await;
        assert_eq!(opened.map(drop), forked, "{case}");

        if fails {
            let refused = reopen(&sessions).await.unwrap_err();
            // The repository by its path, whatever git's own words are.
            let named = shop.repository("web");
            assert!(
                refused.contains(named.to_str().unwrap()),
                "{case}: {refused}"
            );
            assert!(shop.at("libs/auth/one.txt").exists(), "{case}");
            assert!(sessions.refuse_half_back(&shop.folder).is_err(), "{case}");
            unblock(&shop);
        }
        assert_eq!(reopen(&sessions).await, Ok(Restored::OnBranch), "{case}");

        assert!(sessions.refuse_half_back(&shop.folder).is_ok(), "{case}");
        let status = PLACES.map(|place| git(&shop.at(place), &["status", "--porcelain"]));
        assert_eq!(status, ["M one.txt", "", ""], "{case}");
        assert_eq!(shop.folders(), [NAME], "{case}");
        // None of them is left locked, which would keep the folder for good.
        allowed(&sessions).await;
    }
}

// Covers: a session is read without any worktree being checked out, in a
// directory that is gone again after; a folder deleted while only part of it
// was back still brings all of it back.
// Owner: adding back a folder of worktrees.
#[tokio::test]
async fn a_read_checks_nothing_out_and_a_half_folder_forgets_none() {
    let shop = Shop::new();
    let sessions = &shop.sessions;
    let (_, seen) = allowed(sessions).await;
    delete(sessions, seen).await;
    let mut record = job(sessions);

    let read = sessions
        .restore_worktree(&mut record, Restore::Reading, ProjectTrust::Untrusted)
        .await
        .unwrap();
    let during = files(&shop.folder);
    shop.sessions.end_read_checkout(&record).await;

    assert_eq!(
        (read, during, shop.folder.exists()),
        (Restored::ForReading, BTreeMap::new(), false)
    );

    shop.dies_at(Step::BroughtBack, 1, |sessions| async move {
        reopen(&sessions).await
    })
    .await;
    let restarted = shop.restarted().await;
    let (_, seen) = allowed(&restarted).await;
    assert_eq!(
        delete(&restarted, seen).await,
        WorktreeDeleteOutcome::Deleted
    );
    assert_eq!(reopen(&restarted).await, Ok(Restored::OnBranch));
    assert!(PLACES.iter().all(|place| shop.at(place).exists()));
}

// Covers: worktrees just added for a session that is refused once it opened
// may go only while they hold nothing but their start: a commit, on their
// branch or on none, an edit, or a file beside them keeps all of them, since
// the undo deletes the branches too. Otherwise what someone did there while
// the session was listed is lost unasked.
// Owner: daemon session open (its worktrees), refused after the open.
#[tokio::test]
async fn work_in_a_refused_sessions_new_worktrees_keeps_them() {
    let shop = Shop::unowned();
    let repos = PLACES.map(|place| Placed {
        repository: shop.shop.join(place),
        place: place.into(),
    });
    let made = Made {
        worktree: SessionWorktree {
            branch: BRANCH.to_owned(),
            path: shop.folder.clone(),
            origin: shop.shop.clone(),
        },
        kind: Kind::Folder(repos.to_vec()),
    };
    let kept = || async { shop.sessions.keeps_opened(&made).await.map(wordless) };
    // Commits it started from are not its own, though only what its
    // repository has checked out names them.
    let api = shop.repository("api");
    git(&api, &["checkout", "--quiet", "--detach"]);
    let start = commit(&api, "start.txt");
    git(&shop.at("api"), &["reset", "--quiet", "--hard", &start]);
    let untouched = kept().await;
    let web = shop.at("web");
    std::fs::write(web.join("one.txt"), "edit").unwrap();
    let edited = kept().await;
    git(&web, &["checkout", "--quiet", "one.txt"]);
    std::fs::write(shop.folder.join("notes.txt"), "note").unwrap();
    let beside = kept().await;
    std::fs::remove_file(shop.folder.join("notes.txt")).unwrap();
    commit(&web, "new.txt");
    let committed = kept().await;
    git(&web, &["checkout", "--quiet", "--detach", "HEAD~1"]);
    let left_behind = kept().await;
    git(&web, &["checkout", "--quiet", "--detach", BRANCH]);
    git(&web, &["branch", "--quiet", "-D", BRANCH]);
    let on_no_branch = kept().await;

    let on_branch = Some(WorktreeVerdict::Failed {
        error: String::new(),
    });
    assert_eq!(
        [
            untouched,
            edited,
            beside,
            committed,
            left_behind,
            on_no_branch,
        ],
        [
            None,
            Some(within("web", WorktreeInFolderVerdict::Dirty)),
            Some(WorktreeVerdict::LooseFiles { files: 1 }),
            on_branch.clone(),
            on_branch,
            Some(within("web", failed_within())),
        ]
    );
}

/// Deletes the session the folder was added for, as the daemon does.
fn delete_session(sessions: &Sessions) {
    sessions.forget_session(job(sessions).subject.session().unwrap());
}

/// What the daemon keeps of the one session.
fn kept(sessions: &Sessions) -> Option<Presence> {
    sessions.jobs.list().first().map(|job| job.presence)
}

async fn clean_up(sessions: &Sessions) {
    let pass = Pass {
        prune: Prune::Now,
        measure: false,
    };
    sessions.prune_worktrees(pass).await.unwrap();
}

// Covers: the job of a deleted session stays while its folder holds any of
// its worktrees, whether cleanup keeps them, they were only half back or a
// failed delete left them set aside, and
// goes with the folder, whether cleanup, a person or the next daemon removes
// it.
// Owner: what the daemon keeps of a session (folders of worktrees).
#[tokio::test]
async fn a_deleted_sessions_job_goes_with_its_folder_of_worktrees() {
    let shop = Shop::new();
    std::fs::write(shop.at("web/one.txt"), "edit").unwrap();
    delete_session(&shop.sessions);
    clean_up(&shop.sessions).await;
    assert_eq!(kept(&shop.sessions), Some(Presence::Deleted));
    git(&shop.at("web"), &["checkout", "--quiet", "one.txt"]);
    clean_up(&shop.sessions).await;
    assert_eq!((kept(&shop.sessions), shop.folders()), (None, vec![]));

    let half_back = Shop::new();
    let (_, seen) = allowed(&half_back.sessions).await;
    delete(&half_back.sessions, seen).await;
    half_back
        .dies_at(Step::BroughtBack, 1, |sessions| async move {
            reopen(&sessions).await
        })
        .await;
    let sessions = half_back.restarted().await;
    delete_session(&sessions);
    // Nothing brings the rest back now, so other sessions may work there.
    let others = sessions.refuse_half_back(&half_back.folder);
    assert_eq!((kept(&sessions), others), (Some(Presence::Deleted), Ok(())));
    let (_, seen) = allowed(&sessions).await;
    assert_eq!(
        delete(&sessions, seen).await,
        WorktreeDeleteOutcome::Deleted
    );
    assert_eq!((kept(&sessions), half_back.folders()), (None, vec![]));

    // As Windows leaves it when something opens a file in it meanwhile.
    let waiting = Shop::new();
    delete_session(&waiting.sessions);
    let aside = Aside::checking(&waiting.root.join("worktrees"), NAME);
    std::fs::rename(&waiting.folder, aside).unwrap();
    clean_up(&waiting.sessions).await;
    assert_eq!(kept(&waiting.sessions), Some(Presence::Deleted));
    waiting.restarted().await;
    assert_eq!(waiting.folders(), [NAME]);

    let cut_short = Shop::new();
    delete_session(&cut_short.sessions);
    let (_, seen) = allowed(&cut_short.sessions).await;
    cut_short
        .dies_at(Step::Forgotten, 1, |sessions| async move {
            delete(&sessions, seen).await
        })
        .await;
    let restarted = cut_short.restarted().await;
    assert_eq!((kept(&restarted), cut_short.folders()), (None, vec![]));
}

// Covers: a session deleted while only part of its folder was back is not
// found, and the rest of its worktrees stay away, though its job is kept
// for the part on disk.
// Owner: reopening a session (folders of worktrees).
#[tokio::test]
async fn a_deleted_session_does_not_come_back_with_its_worktrees() {
    let Some(rho_home) = isolated_delete_home() else {
        return;
    };
    std::fs::create_dir_all(rho_home.join("sessions")).unwrap();
    let shop = Shop::new();
    let (_, seen) = allowed(&shop.sessions).await;
    delete(&shop.sessions, seen).await;
    shop.dies_at(Step::BroughtBack, 1, |sessions| async move {
        reopen(&sessions).await
    })
    .await;
    let sessions = shop.restarted().await;
    let id = job(&sessions).subject.session().unwrap().clone();
    delete_session(&sessions);
    let with = OpenWith::under(CallerContext::ROOT, &Default::default(), Default::default());

    let open = sessions.begin_open();
    let reopened = sessions
        .reopen(
            &open,
            &id,
            &with.unwrap(),
            FirstTurn::Prompt,
            /*within*/ None,
        )
        .await;

    assert_eq!(
        (
            reopened.err().and_then(|error| error.error_code()),
            shop.known_there()
        ),
        (Some(ErrorCode::SessionNotFound), [1, 0, 0])
    );
    assert_eq!(kept(&sessions), Some(Presence::Deleted));
}

// Covers: a session under a limit whose files were away gets its folder of
// worktrees back, and is held to the limit still, also by the next daemon.
// Owner: what the daemon keeps of a session (folders of worktrees).
#[tokio::test]
async fn a_session_whose_files_were_away_gets_its_worktrees_and_limit_back() {
    let shop = Shop::unowned();
    let limit = CallerContext {
        depth: 1,
        scope: Scope::FULL,
    };
    let id = rho_sdk::SessionId::new();
    let record = JobRecord {
        worktree: Some(SessionWorktree {
            branch: BRANCH.to_owned(),
            path: shop.folder.clone(),
            origin: shop.shop.clone(),
        }),
        grant_limit: Some(limit.clone()),
        ..JobRecord::new_session(JobId::generate(), shop.folder.clone(), id.clone())
    };
    shop.sessions.jobs.register(record).unwrap();
    let (_, seen) = allowed(&shop.sessions).await;
    delete(&shop.sessions, seen).await;

    shop.sessions.jobs.files_away(&id);
    clean_up(&shop.sessions).await;
    let away = kept(&shop.sessions);
    shop.sessions.jobs.files_back(&id);
    let restored = reopen(&shop.sessions).await;

    let restarted = shop.restarted().await;
    let after = job(&restarted);
    assert_eq!(
        (away, restored, shop.known_there()),
        (Some(Presence::Away), Ok(Restored::OnBranch), [1, 1, 1])
    );
    assert_eq!(
        (after.presence, after.held(CallerContext::ROOT)),
        (Presence::There, limit)
    );
}

// Covers: the removal of a single worktree is read from, and written to, the
// fields an older rho has, and that of a folder is in none of them: an older
// rho would add one worktree where the folder was.
// Owner: the job record (compatibility with an older daemon).
#[test]
fn an_older_daemon_finds_only_the_removal_of_a_single_worktree() {
    let mut record = JobRecord::new_session(
        JobId::generate(),
        "/worktrees/shop".into(),
        rho_sdk::SessionId::new(),
    );
    record.worktree = Some(SessionWorktree {
        branch: "own".to_owned(),
        path: "/worktrees/shop".into(),
        origin: "/shop".into(),
    });
    let single = Removed::Worktree(RemovedWorktree {
        commit: "abc".to_owned(),
        branch: Some("switched".to_owned()),
        git_dir: Some("/shop/.git".into()),
    });
    let folder = Removed::Folder(vec![RemovedInFolder {
        place: "api".into(),
        git_dir: "/shop/api/.git".into(),
        commit: "abc".to_owned(),
        branch: None,
    }]);
    let mut wrote = |removed: &Removed| {
        record.set_removed_worktree(Some(removed.clone()));
        let mut written = serde_json::to_value(&record).unwrap();
        let read: JobRecord = serde_json::from_value(written.clone()).unwrap();
        let older = ["worktree_removed_at", "worktree_branch", "worktree_git_dir"]
            .map(|field| written[field].take());
        (read.removed_worktree(), older)
    };

    assert_eq!(
        [wrote(&folder), wrote(&single)],
        [
            (Some(folder), [const { serde_json::Value::Null }; 3]),
            (
                Some(single),
                ["abc", "switched", "/shop/.git"].map(serde_json::Value::from)
            ),
        ]
    );
}

// Covers: a folder of worktrees whose own session is long unused stays whole
// while another session worked in one of them within a day, or one of them has
// commits that no branch has, though main has their changes.
// Owner: daemon worktree cleanup (folders of worktrees).
#[tokio::test]
async fn another_sessions_work_in_one_keeps_the_whole_folder() {
    for (ago, squashed, stays) in [
        (60 * 60, false, true),
        (48 * 60 * 60, false, false),
        (48 * 60 * 60, true, true),
    ] {
        let shop = Shop::unowned();
        if squashed {
            let at = shop.at(PLACES[1]);
            git(&at, &["checkout", "--quiet", "--detach"]);
            commit(&at, "work.txt");
            let repository = shop.repository(PLACES[1]);
            std::fs::write(repository.join("else.txt"), "else\n").unwrap();
            git(&repository, &["add", "else.txt"]);
            commit(&repository, "work.txt");
        }
        let jobs = &shop.sessions.jobs;
        let job = |workspace: PathBuf, updated_at| JobRecord {
            updated_at,
            ..JobRecord::new_session(JobId::generate(), workspace, rho_sdk::SessionId::new())
        };
        let worktree = SessionWorktree {
            branch: BRANCH.to_owned(),
            path: shop.folder.clone(),
            origin: shop.shop.clone(),
        };
        let owner = JobRecord {
            worktree: Some(worktree),
            ..job(shop.folder.clone(), 1)
        };
        jobs.register(owner).unwrap();
        jobs.register(job(shop.at(PLACES[0]), unix_now() - ago))
            .unwrap();
        let before = files(&shop.folder);

        let pass = Pass {
            prune: Prune::Unasked,
            measure: false,
        };
        shop.sessions.prune_worktrees(pass).await.unwrap();

        let after = shop.folder.exists().then(|| files(&shop.folder));
        assert_eq!(after, stays.then_some(before), "{ago}, {squashed}");
    }
}
