use std::{path::PathBuf, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{ErrorCode, WorktreeDeletion, WorktreeToDelete};
use rho_sdk::CancellationToken;
use tempfile::TempDir;

use super::{
    super::{open::Workspace, unattended::SavedOpening},
    Restore, Restored, Sessions,
};
use crate::{
    app::{
        daemon_host::{
            jobs::{JobId, JobRecord, JobRegistry, JobStore},
            machine_git::Found,
        },
        pull_requests::ScriptedForge,
    },
    daemon::Ending,
    git::test_git::git,
    permission::PermissionMode,
    workspace::{ProjectTrust, ProjectTrusts},
    worktree::{
        add, add_repos,
        test_held::{folder_of_repositories, locks, post_checkout, Held, TRIPWIRE},
        Allowed, Aside, Start,
    },
};

fn daemon(home: &TempDir) -> Arc<Sessions> {
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    Sessions::new(jobs, home.path(), ScriptedForge::new())
}

/// A session whose worktree, of one repository or a folder that holds one,
/// was removed with a commit of its own.
struct Removed {
    home: TempDir,
    sessions: Arc<Sessions>,
    repository: PathBuf,
    /// The repository's worktree, on `branch` at `commit`.
    path: PathBuf,
    branch: String,
    commit: String,
    held: Held,
}

impl Removed {
    async fn new(folder: bool) -> Self {
        let home = TempDir::new().unwrap();
        // Else the daemon can't tell what is saved, and keeps every worktree.
        std::fs::create_dir_all(home.path().join("sessions/elsewhere")).unwrap();
        let sessions = daemon(&home);
        let workspace = folder_of_repositories(home.path(), &["repo"], &[]);
        let repository = workspace.join("repo");
        std::fs::write(repository.join(".gitattributes"), "*.txt filter=held\n").unwrap();
        git(&repository, &["add", "."]);
        git(&repository, &["commit", "--quiet", "-m", "filter"]);
        let root = &sessions.worktrees.root;
        let (worktree, path) = if folder {
            let never = CancellationToken::new();
            let repos = [PathBuf::from("repo")];
            let added = add_repos(root, &workspace, &repos, Start::Head, Allowed::All, &never);
            let worktree = added.await.unwrap().worktree;
            let path = worktree.path.join("repo");
            (worktree, path)
        } else {
            let worktree = add(root, &repository, Start::Head, Allowed::All)
                .await
                .unwrap()
                .worktree;
            let path = worktree.path.clone();
            (worktree, path)
        };
        std::fs::write(path.join("work.txt"), "work").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "--quiet", "-m", "work"]);
        let commit = git(&path, &["rev-parse", "HEAD"]);
        let session = rho_sdk::SessionId::new();
        // Its own programs hold git, as they do in Bypass.
        let setup = rho_protocol::SessionSetup::default();
        let trusts = ProjectTrusts::UNTRUSTED;
        let opening = SavedOpening::of_setup(&setup, trusts, PermissionMode::Bypass);
        let record = JobRecord {
            worktree: Some(worktree.clone()),
            opening: Some(opening),
            ..JobRecord::new_session(JobId::generate(), worktree.path.clone(), session)
        };
        sessions.jobs.register(record).unwrap();
        let listed = sessions.list_worktree_folders(/*measure*/ false).await;
        let listed = listed.unwrap().remove(0);
        let WorktreeDeletion::Allowed { seen, .. } = listed.deletion else {
            panic!("{listed:?}");
        };
        let asked = vec![WorktreeToDelete::new(listed.name, seen)];
        sessions.delete_worktree_folders(asked).await.unwrap();
        assert!(!worktree.path.exists());
        Self {
            held: Held::new(home.path()),
            home,
            sessions,
            repository,
            path,
            branch: worktree.branch,
            commit,
        }
    }

    /// Reopens the session in a daemon that stops at once, or once git is
    /// `held`. What that is refused with.
    async fn reopen_until_stopped(&mut self, held: bool) -> Option<ErrorCode> {
        let mut record = self.sessions.jobs.list().remove(0);
        let reopening =
            self.sessions
                .restore_worktree(&mut record, Restore::Turns, ProjectTrust::Untrusted);
        let (refused, ()) = tokio::join!(tokio::time::timeout(TRIPWIRE, reopening), async {
            if held {
                self.held.arrived(1).await;
            }
            self.sessions.stopping.cancel();
        });
        let refused = refused.expect("it waited for git");
        refused.err().and_then(|error| error.error_code())
    }

    /// Reopens the session in the next daemon.
    async fn reopen(&self) -> Result<Restored, String> {
        let sessions = daemon(&self.home);
        let mut record = sessions.jobs.list().remove(0);
        sessions
            .restore_worktree(&mut record, Restore::Turns, ProjectTrust::Untrusted)
            .await
            .map_err(|error| error.message)
    }

    fn assert_all_back(&self) {
        let path = &self.path;
        assert_eq!(
            (
                git(path, &["rev-parse", "HEAD"]),
                git(path, &["branch", "--show-current"]),
                git(path, &["status", "--porcelain"]),
                std::fs::read_to_string(path.join("work.txt")).unwrap(),
            ),
            (
                self.commit.clone(),
                self.branch.clone(),
                String::new(),
                "work".to_owned()
            ),
        );
    }
}

// Covers: a reopen the daemon's stop cuts short, before git adds the removed
// worktree back, amid its files or in the repository's hook, costs none of
// the commits it held: it answers that the daemon stops, leaves no lock of
// git's, and the next daemon's reopen brings all of it back on its branch.
// Owner: daemon session worktrees (what a stop cuts short).
#[tokio::test]
async fn a_reopen_cut_short_brings_everything_back_next_time() {
    #[derive(Clone, Copy, Debug)]
    enum Cut {
        Before,
        AmidFiles,
        InHook,
    }
    let cases = [false, true]
        .into_iter()
        .flat_map(|folder| [Cut::Before, Cut::AmidFiles, Cut::InHook].map(|cut| (folder, cut)));
    for (folder, cut) in cases {
        let mut removed = Removed::new(folder).await;
        let repository = removed.repository.clone();
        match cut {
            Cut::Before => {}
            Cut::AmidFiles => removed.held.at_files(&repository),
            Cut::InHook => post_checkout(&repository, &removed.held.script()),
        }

        let held = !matches!(cut, Cut::Before);
        let refused = removed.reopen_until_stopped(held).await;
        let locked = locks(&repository);
        match cut {
            Cut::Before => {}
            Cut::AmidFiles => {
                git(&repository, &["config", "--unset", "filter.held.smudge"]);
            }
            Cut::InHook => {
                std::fs::remove_file(repository.join(".git/hooks/post-checkout")).unwrap();
            }
        }
        let back = removed.reopen().await;

        assert_eq!(
            (refused, locked, back),
            (
                Some(ErrorCode::DaemonStopping),
                Vec::new(),
                Ok(Restored::OnBranch)
            ),
            "folder {folder}, {cut:?}"
        );
        removed.assert_all_back();
    }
}

// Covers: when the hook of a reopen cut short had written files already, they
// stay where they are, since someone may have worked there meanwhile. The
// next reopen says so, and once they are moved away it brings all back.
// Owner: daemon session worktrees (what a stop cuts short).
#[tokio::test]
async fn what_a_hook_cut_short_had_written_is_not_deleted() {
    for folder in [false, true] {
        let mut removed = Removed::new(folder).await;
        let script = format!("echo x > made; {}", removed.held.script());
        post_checkout(&removed.repository, &script);

        let refused = removed.reopen_until_stopped(/*held*/ true).await;
        std::fs::remove_file(removed.repository.join(".git/hooks/post-checkout")).unwrap();
        let in_the_way = removed.reopen().await;
        let made = removed.path.join("made").exists();
        let away = removed.home.path().join("moved");
        std::fs::rename(removed.path.join("made"), away).unwrap();
        let back = removed.reopen().await;

        assert_eq!(refused, Some(ErrorCode::DaemonStopping), "folder {folder}");
        assert!(
            in_the_way.is_err() && made,
            "folder {folder}: {in_the_way:?}"
        );
        assert_eq!(back, Ok(Restored::OnBranch), "folder {folder}");
        removed.assert_all_back();
    }
}

// Covers: when the hook of a reopen cut short had written only files git
// ignores, the next reopen makes the checkout anew and runs the hook again.
// In a folder of worktrees it does so only for one that rho's own lock is on:
// any other is back already, so it stays as it is, with its files.
// Owner: daemon session worktrees (what a stop cuts short).
#[tokio::test]
async fn ignored_files_of_a_hook_cut_short_go_with_the_checkout() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        Alone,
        /// Its repository names a program, so rho can't tell by the files alone
        /// that no person added it.
        AloneWithProgram,
        InFolder,
        InFolderUnlocked,
        InFolderLockedBySomeone,
    }
    for (case, folder, anew) in [
        (Case::Alone, false, true),
        (Case::AloneWithProgram, false, true),
        (Case::InFolder, true, true),
        (Case::InFolderUnlocked, true, false),
        (Case::InFolderLockedBySomeone, true, false),
    ] {
        let mut removed = Removed::new(folder).await;
        let info = removed.repository.join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude"), "made\nran\n").unwrap();
        if matches!(case, Case::AloneWithProgram) {
            git(
                &removed.repository,
                &["config", "core.sshCommand", "ssh -v"],
            );
        }
        let script = format!("echo x > made; {}", removed.held.script());
        post_checkout(&removed.repository, &script);

        removed.reopen_until_stopped(/*held*/ true).await;
        post_checkout(&removed.repository, "echo x > ran");
        let path = removed.path.to_str().unwrap();
        let steps: &[&str] = match case {
            Case::Alone | Case::AloneWithProgram | Case::InFolder => &[],
            Case::InFolderUnlocked => &["unlock"],
            Case::InFolderLockedBySomeone => &["unlock", "lock"],
        };
        for step in steps {
            git(&removed.repository, &["worktree", step, path]);
        }
        let back = removed.reopen().await;

        let there = ["made", "ran"].map(|file| removed.path.join(file).exists());
        assert_eq!(
            (back, there),
            (Ok(Restored::OnBranch), [!anew, anew]),
            "{case:?}"
        );
        removed.assert_all_back();
    }
}

// Covers: a checkout in a folder of worktrees that was out of its place, being
// checked a last time, when the daemon went down is put back, with what someone
// had just written there, rather than deleted or made anew beside it.
// Owner: daemon session worktrees (what a stop cuts short).
#[tokio::test]
async fn a_checkout_set_aside_when_the_daemon_died_is_put_back() {
    let mut removed = Removed::new(/*folder*/ true).await;
    post_checkout(&removed.repository, &removed.held.script());
    removed.reopen_until_stopped(/*held*/ true).await;
    std::fs::remove_file(removed.repository.join(".git/hooks/post-checkout")).unwrap();
    let written = removed.path.join("written");
    std::fs::write(&written, "work").unwrap();
    let checking = Aside::checking(removed.path.parent().unwrap(), "repo");
    std::fs::rename(&removed.path, &checking).unwrap();

    let refused = removed.reopen().await;

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(std::fs::read_to_string(&written).unwrap(), "work");
    assert!(!checking.exists());
}

// Covers: a stop waits for the git of an open whose own task was dropped as
// the daemon stopped, as a trigger's or the bot's is, and what git had made
// goes. Otherwise a worktree nothing names stays, with its hook running.
// Owner: daemon session worktrees (what a stop cuts short).
#[tokio::test]
async fn a_stop_waits_for_the_git_of_an_open_that_was_dropped() {
    let home = TempDir::new().unwrap();
    let sessions = daemon(&home);
    let repository = folder_of_repositories(home.path(), &["repo"], &[]).join("repo");
    let mut held = Held::new(home.path());
    post_checkout(&repository, &held.script());
    let workspace = Workspace::parse("cwd", &repository).unwrap();
    let opening = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        async move {
            let added = sessions.add_worktree(
                workspace,
                Found::InRepo,
                Vec::new(),
                Start::Head,
                Allowed::All,
            );
            added.await.is_ok()
        }
    });
    held.arrived(1).await;

    opening.abort();
    assert!(opening.await.unwrap_err().is_cancelled());
    let stop = sessions.stop(Ending::Restart, tokio::time::Instant::now());
    tokio::time::timeout(TRIPWIRE, stop).await.unwrap();

    let left = std::fs::read_dir(&sessions.worktrees.root).unwrap().count();
    let branches = git(&repository, &["for-each-ref", "refs/heads/rho"]);
    assert_eq!((left, branches), (0, String::new()));
}
