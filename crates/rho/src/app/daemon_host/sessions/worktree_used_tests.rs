use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::{
            jobs::{JobId, JobRegistry, JobStore},
            sessions::{
                unattended::SavedOpening,
                worktree::{Act, Pass, Prune, Restore, Restored},
                worktree_delete::Step,
            },
        },
        pull_requests::ScriptedForge,
    },
    git::test_git::git,
    permission::PermissionMode,
    workspace::{ProjectTrust, ProjectTrusts},
    worktree::Start,
};

const HOUR: u64 = 60 * 60;

/// A daemon, and the merged worktree it added for a session unused for days,
/// with a file git ignores in it.
struct Fixture {
    home: TempDir,
    repository: PathBuf,
    sessions: Arc<Sessions>,
    owner: JobRecord,
    path: PathBuf,
}

impl Fixture {
    async fn new() -> Self {
        let home = TempDir::new().unwrap();
        // Of a session elsewhere, so what is saved can be read.
        std::fs::create_dir_all(home.path().join("sessions/elsewhere")).unwrap();
        let repository = home.path().join("repo");
        std::fs::create_dir(&repository).unwrap();
        let repository = crate::paths::canonicalize(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        git(&repository, &["config", "core.autocrlf", "false"]);
        std::fs::write(repository.join(".gitignore"), "ignored.txt\n").unwrap();
        git(&repository, &["add", "."]);
        git(&repository, &["commit", "--quiet", "-m", "base"]);
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
        let added = crate::worktree::add(
            &sessions.worktrees.root,
            &repository,
            Start::Head,
            crate::worktree::Allowed::Nothing,
        )
        .await
        .unwrap();
        let path = added.worktree.path.clone();
        let owner = JobRecord {
            worktree: Some(added.worktree),
            updated_at: 1,
            ..new_session(&added.cwd)
        };
        sessions.jobs.register(owner.clone()).unwrap();
        let fixture = Self {
            home,
            repository,
            sessions,
            owner,
            path,
        };
        fixture.ignore_a_file();
        fixture
    }

    fn ignore_a_file(&self) {
        std::fs::write(self.path.join("ignored.txt"), "an hour of work").unwrap();
    }

    /// Whether the worktree is there with the file git ignores.
    fn is_whole(&self) -> bool {
        self.path.join("ignored.txt").exists()
    }

    fn owner_session(&self) -> &rho_sdk::SessionId {
        self.owner.subject.session().unwrap()
    }

    /// Saves a session that last worked `ago` seconds ago in a folder in the
    /// worktree, and gives its transcript.
    fn saved(&self, ago: u64) -> PathBuf {
        let below = self.path.join("below");
        // Git does not see an empty folder.
        std::fs::create_dir_all(&below).unwrap();
        let below = crate::paths::canonicalize(&below).unwrap();
        let root = self.home.path().join("sessions");
        let saved = StoredSession::create_in_root(&root, &below).unwrap();
        let path = saved.path().to_owned();
        drop(saved);
        set_age(&path, ago);
        path
    }

    /// Removes the worktree and adds the checkout a read of its session gets
    /// when its branch is checked out elsewhere: the commit, on no branch.
    /// Gives the session's job.
    async fn read_checkout(&self) -> JobRecord {
        self.prune(Prune::Now).await;
        let mut owner = self.sessions.jobs.get(&self.owner.id).unwrap();
        let branch = &self.owner.worktree.as_ref().unwrap().branch;
        git(&self.repository, &["checkout", "--quiet", branch]);
        let read = self
            .sessions
            .restore_worktree(&mut owner, Restore::Reading, ProjectTrust::Untrusted)
            .await;
        assert_eq!(read.unwrap(), Restored::ForReading);
        owner
    }

    async fn prune(&self, prune: Prune) {
        let pass = Pass {
            prune,
            measure: false,
        };
        self.sessions.prune_worktrees(pass).await.unwrap();
    }
}

fn new_session(workspace: &Path) -> JobRecord {
    let session = rho_sdk::SessionId::new();
    JobRecord::new_session(JobId::generate(), workspace.to_owned(), session)
}

fn set_age(file: &Path, ago: u64) {
    let file = std::fs::File::options().write(true).open(file).unwrap();
    let then = SystemTime::now() - Duration::from_secs(ago);
    file.set_modified(then).unwrap();
}

/// Commits a file at `at`, the same one wherever, and gives the commit.
fn commit_file(at: &Path) -> String {
    std::fs::write(at.join("work.txt"), "work\n").unwrap();
    git(at, &["add", "work.txt"]);
    let message = format!("work in {}", at.display());
    git(at, &["commit", "--quiet", "-m", &message]);
    git(at, &["rev-parse", "HEAD"])
}

/// What another session left of its work in the worktree.
type Other = fn(&Fixture);

// Covers: a worktree whose own session is long unused, or deleted, stays with
// its ignored files while another session worked in it within a day, one only
// saved too, as `rho run` leaves, or when that can't be told, and while it has
// commits that no branch has, though main has their changes. It goes once the
// work is longer ago, and when a person asks for the cleanup.
// Owner: daemon worktree cleanup (what keeps a folder from the daemon's own).
#[tokio::test]
async fn another_sessions_work_keeps_a_worktree_from_the_daemons_own_cleanup() {
    let job: Other = |fixture| {
        let record = JobRecord {
            updated_at: unix_now() - HOUR,
            ..new_session(&fixture.path)
        };
        fixture.sessions.jobs.register(record).unwrap();
    };
    let squashed: Other = |fixture| {
        git(&fixture.path, &["checkout", "--quiet", "--detach"]);
        for at in [&fixture.path, &fixture.repository] {
            commit_file(at);
        }
    };
    let cases: [(&str, Other, bool); 8] = [
        ("commits on no branch, squash-merged", squashed, true),
        ("none", |_| {}, false),
        ("a job", job, true),
        ("saved", |fixture| drop(fixture.saved(HOUR)), true),
        (
            "saved long ago",
            |fixture| drop(fixture.saved(48 * HOUR)),
            false,
        ),
        (
            "saved in a folder gone since",
            |fixture| {
                fixture.saved(HOUR);
                std::fs::remove_dir(fixture.path.join("below")).unwrap();
            },
            true,
        ),
        (
            "one that can't be read",
            |fixture| std::fs::write(fixture.saved(HOUR), "not a header").unwrap(),
            true,
        ),
        (
            "nothing saved is there",
            |fixture| std::fs::remove_dir_all(fixture.home.path().join("sessions")).unwrap(),
            true,
        ),
    ];
    let mut found = Vec::new();
    let mut expected = Vec::new();
    for (case, other, stays) in cases {
        for owner_deleted in [false, true] {
            let fixture = Fixture::new().await;
            if owner_deleted {
                fixture
                    .sessions
                    .forget_session(fixture.owner_session())
                    .await;
            }
            other(&fixture);

            fixture.prune(Prune::Unasked).await;
            let after_its_own = fixture.is_whole();
            fixture.prune(Prune::Now).await;
            let after_a_persons = fixture.path.exists();
            found.push((case, owner_deleted, after_its_own, after_a_persons));
            expected.push((case, owner_deleted, stays, false));
        }
    }
    assert_eq!(found, expected);
}

// Covers: a session dropped with nothing saved takes its new worktree with it
// at once, but not while another session worked there.
// Owner: daemon worktree cleanup (what keeps a folder from the daemon's own).
#[tokio::test]
async fn a_dropped_sessions_worktree_stays_with_another_session_in_it() {
    for (other, stays) in [(false, false), (true, true)] {
        let fixture = Fixture::new().await;
        let dropped = JobRecord {
            updated_at: unix_now(),
            ..fixture.owner.clone()
        };
        fixture.sessions.jobs.register(dropped.clone()).unwrap();
        if other {
            fixture.saved(HOUR);
        }

        fixture
            .sessions
            .forget_session(fixture.owner_session())
            .await;
        fixture
            .sessions
            .prune_worktree(&dropped, Prune::Unasked, Act::Remove)
            .await;

        assert_eq!(fixture.is_whole(), stays);
    }
}

// Covers: the checkout added to read a session goes after the read, however
// lately another session worked in the worktree it had before, unless another
// session worked in this one, or opens in it as it is removed. Then it stays
// with the ignored files, and the session's next opening is refused rather
// than put its own worktree in the place.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[tokio::test]
async fn a_checkout_for_a_read_stays_with_another_session_in_it() {
    let works: Other = |fixture| {
        fixture.saved(0);
    };
    let opens: Other = |fixture| {
        let (path, opening) = (fixture.path.clone(), std::sync::Mutex::new(None));
        *fixture.sessions.worktrees.at_delete_step.lock().unwrap() = Some(Box::new(move |step| {
            if step == Step::Checked {
                *opening.lock().unwrap() = Some(crate::worktree::opening(&path));
            }
        }));
    };
    let cases: [(&str, Other, bool); 3] = [
        ("worked before", |_| {}, false),
        ("works", works, true),
        ("opens", opens, true),
    ];
    let mut found = Vec::new();
    for (case, other, _) in cases {
        let fixture = Fixture::new().await;
        fixture.saved(HOUR);
        let mut owner = fixture.read_checkout().await;
        fixture.ignore_a_file();
        other(&fixture);

        let sessions = &fixture.sessions;
        sessions.end_read_checkout(&owner).await;
        let after_the_read = fixture.is_whole();
        git(&fixture.repository, &["checkout", "--quiet", "main"]);
        let opened = sessions
            .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
            .await;
        found.push((case, after_the_read, opened.is_err(), fixture.is_whole()));
    }
    let expected = cases.map(|(case, _, stays)| (case, stays, stays, stays));
    assert_eq!(found, expected);
}

// Covers: commits another session made in the checkout added for a read,
// which are on no branch, outlast the day its work keeps the checkout: the
// session's next opening is refused, and names the commit. Once a branch has
// it, the session opens.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[tokio::test]
async fn commits_in_a_checkout_for_a_read_are_not_lost() {
    let fixture = Fixture::new().await;
    let mut owner = fixture.read_checkout().await;
    let commit = commit_file(&fixture.path);
    let other = fixture.saved(0);
    fixture.sessions.end_read_checkout(&owner).await;
    git(&fixture.repository, &["checkout", "--quiet", "main"]);
    // Two days pass.
    set_age(&other, 48 * HOUR);
    set_age(&fixture.path.join(".git"), 48 * HOUR);

    let refused = fixture
        .sessions
        .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
        .await
        .unwrap_err();
    let listed = git(&fixture.repository, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        (
            refused.error_code(),
            refused.message.contains(&commit),
            fixture.path.exists(),
            listed.contains(&commit),
        ),
        (Some(ErrorCode::SessionOpenFailed), true, true, true)
    );

    git(&fixture.repository, &["branch", "kept", &commit]);
    let opened = fixture
        .sessions
        .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
        .await;
    assert_eq!(opened.unwrap(), Restored::OnBranch);
}

/// A session whose worktree was removed, and git killed amid the files as it
/// was added back. Gives the session's job.
async fn killed_adding_back(fixture: &Fixture) -> JobRecord {
    fixture.prune(Prune::Now).await;
    let branch = &fixture.owner.worktree.as_ref().unwrap().branch;
    let path = fixture.path.to_str().unwrap();
    // As git leaves it: locked in its own words, and no index yet.
    let add = ["worktree", "add", "--quiet", "--no-checkout", path, branch];
    git(&fixture.repository, &add);
    let lock = ["worktree", "lock", "--reason", "initializing", path];
    git(&fixture.repository, &lock);
    fixture.sessions.jobs.get(&fixture.owner.id).unwrap()
}

/// Goes on from [`killed_adding_back`] to where git wrote the index, but had
/// not unlocked it yet.
fn all_files_there(fixture: &Fixture) {
    git(&fixture.path, &["reset", "--quiet", "--hard"]);
}

// Covers: a half-added worktree is not swapped out under another session that
// opened there since, which has no process in it.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[tokio::test]
async fn a_half_added_worktree_with_a_session_open_in_it_is_left_alone() {
    let fixture = Fixture::new().await;
    let mut owner = killed_adding_back(&fixture).await;
    let before = std::fs::metadata(fixture.path.join(".git"))
        .unwrap()
        .modified()
        .unwrap();
    let opening = crate::worktree::opening(&fixture.path);

    let sessions = &fixture.sessions;
    let opened = sessions
        .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
        .await;

    let after = std::fs::metadata(fixture.path.join(".git"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!((opened.is_err(), after), (true, before));
    drop(opening);
    let again = sessions
        .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
        .await;
    assert_eq!(again.unwrap(), Restored::OnBranch);
}

// Covers: a half-added worktree someone moved, with a link in its place, stays
// as it is: git may be at work behind the link, unseen. Moved back, it is made
// again.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[cfg(unix)]
#[tokio::test]
async fn a_half_added_worktree_behind_a_link_is_left_alone() {
    let fixture = Fixture::new().await;
    let mut owner = killed_adding_back(&fixture).await;
    let moved = fixture.home.path().join("moved");
    std::fs::rename(&fixture.path, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &fixture.path).unwrap();
    std::fs::create_dir(moved.join("empty")).unwrap();

    let sessions = &fixture.sessions;
    let opened = sessions
        .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
        .await;

    assert!(opened.is_err());
    assert!(fixture.path.is_symlink() && moved.join("empty").exists());
    std::fs::remove_file(&fixture.path).unwrap();
    std::fs::rename(&moved, &fixture.path).unwrap();
    let again = sessions
        .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
        .await;
    assert_eq!(again.unwrap(), Restored::OnBranch);
}

// Covers: a session's worktree whose adding back was killed is made again,
// from before git noted whose the folder is until just before it unlocked it,
// also when its folder is gone; not when someone's file is there, which stays
// until it is moved away.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[tokio::test]
async fn a_worktree_git_was_killed_adding_back_comes_back() {
    let cases: [(&str, Other, bool); 6] = [
        ("killed", |_| {}, true),
        (
            "killed with all files there, before git unlocked it",
            all_files_there,
            true,
        ),
        (
            "killed, some files there",
            |fixture| {
                let file = ".gitignore";
                std::fs::copy(fixture.repository.join(file), fixture.path.join(file)).unwrap();
            },
            true,
        ),
        (
            "killed before git noted whose the folder is",
            |fixture| {
                let kept = git(&fixture.path, &["rev-parse", "--absolute-git-dir"]);
                std::fs::remove_file(Path::new(&kept).join("gitdir")).unwrap();
                std::fs::remove_file(fixture.path.join(".git")).unwrap();
            },
            true,
        ),
        (
            "its folder is gone",
            |fixture| std::fs::remove_dir_all(&fixture.path).unwrap(),
            true,
        ),
        (
            "someone's file",
            |fixture| std::fs::write(fixture.path.join("notes.txt"), "notes").unwrap(),
            false,
        ),
    ];
    for (case, then, comes_back) in cases {
        let fixture = Fixture::new().await;
        let mut owner = killed_adding_back(&fixture).await;
        then(&fixture);

        let sessions = &fixture.sessions;
        let opened = sessions
            .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
            .await;

        if !comes_back {
            assert!(opened.is_err(), "{case}");
            let read =
                sessions.restore_worktree(&mut owner, Restore::Reading, ProjectTrust::Untrusted);
            assert_eq!(read.await.unwrap(), Restored::Nothing, "{case}");
            let notes = std::fs::read_to_string(fixture.path.join("notes.txt"));
            assert_eq!(notes.unwrap(), "notes", "{case}");
            std::fs::rename(&fixture.path, fixture.home.path().join("moved")).unwrap();
            let again = sessions
                .restore_worktree(&mut owner, Restore::Turns, ProjectTrust::Untrusted)
                .await;
            assert_eq!(again.unwrap(), Restored::OnBranch, "{case}");
            continue;
        }
        assert_eq!(opened.unwrap(), Restored::OnBranch, "{case}");
        assert_eq!(git(&fixture.path, &["status", "--porcelain"]), "", "{case}");
        let listed = git(&fixture.repository, &["worktree", "list", "--porcelain"]);
        assert!(!listed.contains("locked"), "{case}: {listed}");
    }
}

// Covers: a session's worktree whose files need a program that only its
// repository names. Turns don't open and nothing is left, nor what an add cut
// short left, but one git is still adding stays; a read goes without
// a checkout, also while the branch is checked out elsewhere, where even a
// session that may run anything does, so that its turns open after. One the person
// added back themselves is taken as it is, by a read too, and gets the session's
// own folder, which git does not track. A session that may run anything gets
// its own back.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[cfg(unix)]
#[tokio::test]
async fn a_worktree_that_needs_a_program_comes_back_only_by_hand_or_allowed() {
    let fixture = Fixture::new().await;
    let sessions = &fixture.sessions;
    let reopen = |purpose, mode| {
        let mut owner = sessions.jobs.get(&fixture.owner.id).unwrap();
        owner.workspace = fixture.path.join("below");
        owner.opening = Some(SavedOpening::of_setup(
            &rho_protocol::SessionSetup::default(),
            ProjectTrusts::UNTRUSTED,
            mode,
        ));
        async move {
            let trust = ProjectTrust::Untrusted;
            let restored = sessions.restore_worktree(&mut owner, purpose, trust).await;
            (restored.ok(), owner)
        }
    };
    let text = || std::fs::read_to_string(fixture.path.join(".gitignore")).ok();
    fixture.prune(Prune::Now).await;
    let info = fixture.repository.join(".git/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* filter=x\n").unwrap();
    git(
        &fixture.repository,
        &["config", "filter.x.smudge", "tr a-z A-Z"],
    );

    let (turns, _) = reopen(Restore::Turns, PermissionMode::Supervised).await;
    assert_eq!((turns, fixture.path.exists()), (None, false));

    let worktree = fixture.owner.worktree.as_ref().unwrap();
    let (path, branch) = (worktree.path.to_str().unwrap(), worktree.branch.as_str());
    for (registered, at_work) in [(false, true), (true, false), (true, true)] {
        if registered {
            let mut add = vec!["worktree", "add", "--quiet", "--no-checkout", path, branch];
            if at_work {
                add.insert(2, "--lock");
            }
            git(&fixture.repository, &add);
        } else {
            std::fs::create_dir(&fixture.path).unwrap();
        }
        let active = at_work.then(|| {
            std::process::Command::new("cat")
                .current_dir(&fixture.path)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        });
        let (turns, _) = reopen(Restore::Turns, PermissionMode::Supervised).await;
        if let Some(mut child) = active {
            child.wait().unwrap();
        }
        assert_eq!((turns, fixture.path.exists()), (None, at_work));
        if !registered {
            std::fs::remove_dir(&fixture.path).unwrap();
        }
    }
    git(&fixture.repository, &["worktree", "unlock", path]);
    git(
        &fixture.repository,
        &["worktree", "remove", "--force", path],
    );

    let mut owner = fixture.owner.clone();
    for (elsewhere, mode) in [
        (true, PermissionMode::Bypass),
        (true, PermissionMode::Supervised),
        (false, PermissionMode::Supervised),
    ] {
        let on = if elsewhere { branch } else { "main" };
        git(&fixture.repository, &["checkout", "--quiet", on]);
        let read;
        (read, owner) = reopen(Restore::Reading, mode).await;
        assert_eq!(
            (read, owner.workspace.is_dir(), text()),
            (Some(Restored::ForReading), true, None),
            "branch elsewhere: {elsewhere}"
        );
        sessions.end_read_checkout(&owner).await;
        assert!(!fixture.path.exists());
    }

    let smudged = Some("IGNORED.TXT\n".to_owned());
    for (by_hand, purpose, mode) in [
        (true, Restore::Turns, PermissionMode::Supervised),
        (true, Restore::Reading, PermissionMode::Supervised),
        (true, Restore::Turns, PermissionMode::Bypass),
        (false, Restore::Turns, PermissionMode::Bypass),
    ] {
        if by_hand {
            git(
                &fixture.repository,
                &["worktree", "add", "--quiet", path, branch],
            );
            fixture.ignore_a_file();
        }
        let (restored, opened) = reopen(purpose, mode).await;
        assert_eq!(
            (restored, text(), fixture.is_whole()),
            (Some(Restored::OnBranch), smudged.clone(), by_hand),
        );
        assert!(opened.workspace.is_dir());
        // As removed again, for the next.
        git(
            &fixture.repository,
            &["worktree", "remove", "--force", path],
        );
        sessions
            .record_removed(&owner.id, owner.removed_worktree())
            .await;
    }
}

// Covers: whose word lets a repository's programs run as a session's worktree
// is added back. Bypass doesn't count for one that a linked machine started,
// only the trust in projects' hooks does; and for a read that trust counts
// only if the session last opened with it.
// Owner: daemon worktree cleanup (adding a session's worktree back).
#[cfg(unix)]
#[tokio::test]
async fn a_worktree_comes_back_with_a_program_only_as_its_session_may() {
    let fixture = Fixture::new().await;
    let sessions = &fixture.sessions;
    let git_there = |args: &[&str]| git(&fixture.repository, args);
    let info = fixture.repository.join(".git/info");
    fixture.prune(Prune::Now).await;
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* filter=x\n").unwrap();
    git_there(&["config", "filter.x.smudge", "tr a-z A-Z"]);
    let machine = rho_protocol::DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap();
    let linked = rho_protocol::MachineStarter::new(machine, /*holder*/ None);
    let (yes, no) = (ProjectTrust::Trusted, ProjectTrust::Untrusted);
    let (bypass, supervised) = (PermissionMode::Bypass, PermissionMode::Supervised);
    let (turns, reading) = (Restore::Turns, Restore::Reading);
    let whole = Some(Restored::OnBranch);
    let without = Some(Restored::ForReading);
    let own = None;
    let linked = Some(linked);
    let cases = [
        ("linked, Bypass", turns, &linked, bypass, no, no, None),
        ("linked, trust", turns, &linked, supervised, yes, yes, whole),
        ("own, Bypass", turns, &own, bypass, no, no, whole),
        (
            "read, trust since",
            reading,
            &own,
            supervised,
            no,
            yes,
            without,
        ),
        ("read, trust", reading, &own, supervised, yes, yes, whole),
    ];
    let mut found = Vec::new();
    for (case, purpose, starter, mode, opened_with, now, _) in cases {
        let mut owner = sessions.jobs.get(&fixture.owner.id).unwrap();
        owner.started_by_machine = starter.clone();
        let trusts = ProjectTrusts {
            hooks: opened_with,
            ..ProjectTrusts::UNTRUSTED
        };
        let setup = rho_protocol::SessionSetup::default();
        owner.opening = Some(SavedOpening::of_setup(&setup, trusts, mode));
        let removed = owner.removed_worktree();

        let restored = sessions.restore_worktree(&mut owner, purpose, now).await;

        let restored = restored.ok();
        found.push((case, restored));
        // As before, for the next.
        if restored == without {
            sessions.end_read_checkout(&owner).await;
        }
        if restored == whole {
            let path = fixture.path.to_str().unwrap();
            git_there(&["worktree", "remove", "--force", path]);
            sessions.record_removed(&owner.id, removed).await;
        }
    }
    let expected = cases.map(|(case, .., expected)| (case, expected));
    assert_eq!(found, expected);
}
