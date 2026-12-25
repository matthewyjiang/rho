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
                worktree::{Act, Pass, Prune, Restore, Restored},
                worktree_delete::Step,
            },
        },
        pull_requests::ScriptedForge,
    },
    git::test_git::git,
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
        std::fs::write(repository.join(".gitignore"), "ignored.txt\n").unwrap();
        git(&repository, &["add", "."]);
        git(&repository, &["commit", "--quiet", "-m", "base"]);
        let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
        let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
        let added = crate::worktree::add(&sessions.worktrees.root, &repository, Start::Head)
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

/// What another session left of its work in the worktree.
type Other = fn(&Fixture);

// Covers: a worktree whose own session is long unused, or deleted, stays with
// its ignored files while another session worked in it within a day, one only
// saved too, as `rho run` leaves, or when that can't be told. It goes once
// that is longer ago, and when a person asks for the cleanup.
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
    let cases: [(&str, Other, bool); 7] = [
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
            assert_eq!(fixture.is_whole(), stays, "{case}, {owner_deleted}");

            fixture.prune(Prune::Now).await;
            assert!(!fixture.path.exists(), "{case}, {owner_deleted}");
        }
    }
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
    for (case, other, stays) in cases {
        let fixture = Fixture::new().await;
        let sessions = &fixture.sessions;
        fixture.saved(HOUR);
        fixture.prune(Prune::Now).await;
        let mut owner = sessions.jobs.get(&fixture.owner.id).unwrap();
        // Its branch is checked out elsewhere, so a read gets its commit.
        let branch = &fixture.owner.worktree.as_ref().unwrap().branch;
        git(&fixture.repository, &["checkout", "--quiet", branch]);
        let read = sessions
            .restore_worktree(&mut owner, Restore::Reading)
            .await
            .unwrap();
        assert_eq!(read, Restored::ForReading, "{case}");
        fixture.ignore_a_file();
        other(&fixture);

        sessions.end_read_checkout(&owner).await;
        assert_eq!(fixture.is_whole(), stays, "{case}");

        git(&fixture.repository, &["checkout", "--quiet", "main"]);
        let opened = sessions.restore_worktree(&mut owner, Restore::Turns).await;
        assert_eq!(
            (opened.is_err(), fixture.is_whole()),
            (stays, stays),
            "{case}"
        );
    }
}
