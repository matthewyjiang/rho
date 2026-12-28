use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    DetachReason, SessionNewParams, SessionNewQuery, WorktreeDeletion, WorktreeToDelete,
};
use rho_sdk::CancellationToken;
use tempfile::TempDir;

use super::*;
use crate::{
    app::{
        daemon_host::{
            jobs::{JobId, JobRecord, JobRegistry, JobStore},
            sessions::{
                open::Workspace,
                worktree::{Restore, Restored},
                Pass, Prune, Sessions,
            },
        },
        pull_requests::ScriptedForge,
    },
    git::test_git::git,
    workspace::ProjectTrust,
    worktree::{Allowed, Start},
};

// Covers: the repositories a session's worktree is added of are those
// named, by their folders with `/` between parts, each once and in the
// order named, or the one the folder holds when none are; naming none in a
// folder of several, or a name the folder holds no repository at, is
// refused, naming those it holds. After a search cut short at its limit,
// the names it found are taken, and naming none, or one it did not find,
// is refused saying so. Otherwise a folder of 30 clones gets 30 worktrees
// no one asked for, or a slow disk refuses repositories it found.
// Owner: daemon session worktrees (which repositories of a folder).
#[test]
fn the_repositories_named_are_those_a_worktree_is_added_of() {
    let workspace = Path::new("/work");
    let held = [PathBuf::from("api"), PathBuf::from("src").join("web")];
    let named = |names: &[&str]| {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
    };
    // A case, the names it asks for, and the folders chosen or the refusal.
    type Case = (&'static str, Vec<String>, Result<Vec<PathBuf>, String>);
    let refused = |message: &str| Err(message.to_owned());
    let cases: [Case; 4] = [
        (
            "none named",
            named(&[]),
            refused("/work holds 2 repositories: api, src/web; name the ones to add a worktree of"),
        ),
        (
            "named in another order, one twice",
            named(&["src/web", "api", "src/web"]),
            Ok(vec![held[1].clone(), held[0].clone()]),
        ),
        ("a subset", named(&["src/web"]), Ok(vec![held[1].clone()])),
        (
            "one not held",
            named(&["api", "web"]),
            refused("/work holds no repository at `web`; it holds api, src/web"),
        ),
    ];

    let chosen: Vec<_> = cases
        .iter()
        .map(|(case, names, _)| {
            let chosen = chosen(workspace, &held, false, names).map_err(|error| {
                assert_eq!(error.error_code(), Some(ErrorCode::InvalidParams));
                error.message
            });
            (*case, chosen)
        })
        .collect();

    let one = [held[0].clone()];
    // After a search cut short: those named and found, but no guess.
    let cut_short = |names: &[String]| {
        super::chosen(workspace, &held[..1], true, names)
            .map_err(|error| (error.error_code(), error.message))
    };
    let cut = "could not open session in a worktree: the search for the repositories /work \
               holds stopped at its 2-second limit";
    assert_eq!(
        (
            cut_short(&named(&["api"])),
            cut_short(&named(&["src/web"])),
            cut_short(&[]),
        ),
        (
            Ok(vec![held[0].clone()]),
            Err((
                Some(ErrorCode::SessionOpenFailed),
                format!("{cut} before it found one at `src/web`")
            )),
            Err((
                Some(ErrorCode::SessionOpenFailed),
                format!("{cut}; name the ones to add a worktree of")
            )),
        )
    );
    assert_eq!(
        (chosen, super::chosen(workspace, &one, false, &[]).ok()),
        (
            cases
                .into_iter()
                .map(|(case, _, expected)| (case, expected))
                .collect::<Vec<_>>(),
            Some(one.to_vec()),
        )
    );
}

/// A folder in no repository holding a repository with one commit on
/// `main` at each of `folders`, and a daemon's sessions whose rho home is
/// beside it.
fn folder_of_repositories(home: &TempDir, folders: &[&str]) -> (PathBuf, Arc<Sessions>) {
    let workspace = home.path().join("work");
    for folder in folders {
        let repository = workspace.join(folder);
        std::fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(repository.join("shared.txt"), "base").unwrap();
        git(&repository, &["add", "."]);
        git(&repository, &["commit", "--quiet", "-m", "base"]);
    }
    let workspace = crate::paths::canonicalize(&workspace).unwrap();
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap()));
    let sessions = Sessions::new(jobs, home.path(), ScriptedForge::new());
    (workspace, sessions)
}

// Covers: a session's worktree in a folder of repositories is one folder
// holding a worktree of each repository named, at its place, all on one
// branch, the session working in that folder; naming none in a folder of
// several, or two checkouts of one repository, a clone and a worktree of
// it, is refused, saying why, and adds nothing. Otherwise both checkouts
// try to make the one branch and the whole session fails.
// Owner: daemon session worktrees (a folder of repositories).
#[tokio::test]
async fn a_folder_of_repositories_gets_a_worktree_of_each_one_named() {
    let home = TempDir::new().unwrap();
    let (workspace, sessions) = folder_of_repositories(&home, &["api", "docs", "src/web"]);
    git(
        &workspace.join("api"),
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "feature",
            "../api-feature",
        ],
    );
    let opened_in = Workspace::parse("cwd", &workspace).unwrap();
    let found = sessions
        .folder_repos()
        .look(sessions.forges(), &workspace)
        .await;
    let root = &sessions.worktrees.root;
    let names = |names: &[&str]| {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
    };
    let refusal = |why: NotOpened| {
        let error = RpcError::from(why);
        (error.error_code(), error.message)
    };

    let none_named = add_for_session(
        root,
        &opened_in,
        &found,
        &[],
        Start::Head,
        Allowed::Nothing,
        &CancellationToken::new(),
    )
    .await;
    let one_repository = add_for_session(
        root,
        &opened_in,
        &found,
        &names(&["api", "api-feature"]),
        Start::Head,
        Allowed::Nothing,
        &CancellationToken::new(),
    )
    .await;
    let added_before = std::fs::read_dir(root).map_or(0, Iterator::count);
    let added = add_for_session(
        root,
        &opened_in,
        &found,
        &names(&["src/web", "api"]),
        Start::Head,
        Allowed::Nothing,
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    let folder = &added.made.worktree.path;
    let on = |name: &str| git(&folder.join(name), &["branch", "--show-current"]);
    assert_eq!(
        (
            none_named.err().map(refusal),
            one_repository.err().map(refusal),
            added_before,
            added.workspace.path() == folder.as_path(),
            [on("api"), on("src/web")],
            folder.join("docs").exists(),
        ),
        (
            Some((
                Some(ErrorCode::InvalidParams),
                format!(
                    "{} holds 4 repositories: api, api-feature, docs, src/web; name the ones \
                     to add a worktree of",
                    workspace.display()
                ),
            )),
            Some((
                Some(ErrorCode::InvalidParams),
                format!(
                    "`api` and `api-feature` in {} are checkouts of one repository, and a \
                     worktree of each would make the same branch in it: name only one of them",
                    workspace.display()
                ),
            )),
            0,
            true,
            [
                added.made.worktree.branch.clone(),
                added.made.worktree.branch.clone()
            ],
            false,
        )
    );
}

// Covers: a search cut short before it found any repository is not read as a
// folder that holds none: with names, or with none where git finds no
// repository either, the refusal says the search stopped; a folder in a
// repository still gets a worktree of that. One cut short only once every
// folder was found takes the one there is. Otherwise a slow disk or git tells
// a person their repositories are not there.
// Owner: daemon session worktrees (which repositories of a folder).
#[tokio::test]
async fn a_search_cut_short_with_none_found_is_not_a_folder_of_none() {
    let home = TempDir::new().unwrap();
    let (workspace, sessions) = folder_of_repositories(&home, &["api"]);
    let look = sessions.folder_repos().look(sessions.forges(), &workspace);
    let Found::Folder { repos, .. } = look.await else {
        panic!("it is in no repository");
    };
    let none = Found::Folder {
        repos: Vec::new(),
        cut_short: Some(CutShort::Walking),
    };
    let unread = std::iter::once(workspace.join("api")).collect();
    let all = Found::Folder {
        repos,
        cut_short: Some(CutShort::Reading { unread }),
    };
    let api = ["api".to_owned()];
    let root = &sessions.worktrees.root;
    let mut ended = Vec::new();
    for (folder, found, named) in [
        (workspace.clone(), &none, &api[..]),
        (workspace.clone(), &none, &[]),
        (workspace.join("api"), &none, &[]),
        (workspace.clone(), &all, &[]),
    ] {
        let opened_in = Workspace::parse("cwd", &folder).unwrap();
        let stopping = CancellationToken::new();
        let added = add_for_session(
            root,
            &opened_in,
            found,
            named,
            Start::Head,
            Allowed::Nothing,
            &stopping,
        )
        .await;
        ended.push(added.map(|_| ()).map_err(|why| RpcError::from(why).message));
    }

    let cut = cut(&workspace);
    assert_eq!(
        ended,
        [
            Err(format!("{cut} before it found one at `api`")),
            Err(cut_short_unnamed(&workspace).message),
            Ok(()),
            Ok(()),
        ]
    );
}

// Covers: no worktree is ever added inside another, which cleanup and delete
// refuse: of a repository with another in its files, only the outer one is
// found and can be named.
// Owner: daemon session worktrees (which repositories of a folder).
#[tokio::test]
async fn a_repository_inside_another_gets_no_worktree_of_its_own() {
    let home = TempDir::new().unwrap();
    let (workspace, sessions) = folder_of_repositories(&home, &["src/web", "src"]);
    let opened_in = Workspace::parse("cwd", &workspace).unwrap();
    let look = sessions.folder_repos().look(sessions.forges(), &workspace);
    let found = look.await;
    let root = &sessions.worktrees.root;
    let both = ["src".to_owned(), "src/web".to_owned()];
    let stopping = CancellationToken::new();

    let refused = add_for_session(
        root,
        &opened_in,
        &found,
        &both,
        Start::Head,
        Allowed::Nothing,
        &stopping,
    )
    .await;
    let refused = refused
        .err()
        .and_then(|why| RpcError::from(why).error_code());
    let outer = add_for_session(
        root,
        &opened_in,
        &found,
        &[],
        Start::Head,
        Allowed::Nothing,
        &stopping,
    )
    .await;

    let folder = outer.unwrap().made.worktree.path;
    assert_eq!(
        (
            refused,
            folder.join("src/.git").is_file(),
            folder.join("src/web/.git").exists(),
            std::fs::read_dir(root).unwrap().count(),
        ),
        (Some(ErrorCode::InvalidParams), true, false, 1)
    );
}

// Covers: a folder made for a session is one cleanup removes and a delete
// takes, each whole, and one the session gets back on its branch, with only
// the job's worktree kept of how it was made. Otherwise rho makes folders it
// can't remove, or loses them.
// Owner: daemon session worktrees (what is made is what cleanup takes).
#[tokio::test]
async fn a_folder_made_for_a_session_is_removed_deleted_and_brought_back() {
    let home = TempDir::new().unwrap();
    let (workspace, sessions) = folder_of_repositories(&home, &["api", "src/web"]);
    let opened_in = Workspace::parse("cwd", &workspace).unwrap();
    let look = sessions.folder_repos().look(sessions.forges(), &workspace);
    let found = look.await;
    let names = ["api", "src/web"];
    let (named, stopping) = (names.map(str::to_owned), CancellationToken::new());
    let root = &sessions.worktrees.root;
    let added = add_for_session(
        root,
        &opened_in,
        &found,
        &named,
        Start::Head,
        Allowed::Nothing,
        &stopping,
    )
    .await;
    let added = added.unwrap();
    let (folder, branch) = (
        added.made.worktree.path.clone(),
        added.made.worktree.branch.clone(),
    );
    let session = rho_sdk::SessionId::new();
    let record = JobRecord {
        worktree: Some(added.made.worktree),
        ..JobRecord::new_session(JobId::generate(), folder.clone(), session)
    };
    sessions.jobs.register(record).unwrap();
    drop(added.opening);

    let mut ends = Vec::new();
    for deletes in [false, true] {
        if deletes {
            let listed = sessions
                .list_worktree_folders(/*measure*/ false, /*names*/ None)
                .await;
            let deletion = listed.unwrap().remove(0).deletion;
            let WorktreeDeletion::Allowed { seen, .. } = deletion else {
                panic!("{deletion:?}");
            };
            let name = folder.file_name().unwrap().to_str().unwrap().to_owned();
            let asked = vec![WorktreeToDelete::new(name, seen)];
            sessions.delete_worktree_folders(asked).await.unwrap();
        } else {
            let pass = Pass {
                prune: Prune::Now,
                measure: false,
            };
            sessions.prune_worktrees(pass).await.unwrap();
        }
        let gone = !folder.exists();
        let mut record = sessions.jobs.list().remove(0);
        let back = sessions
            .restore_worktree(&mut record, Restore::Turns, ProjectTrust::Untrusted)
            .await;
        let on = names.map(|name| git(&folder.join(name), &["branch", "--show-current"]));
        ends.push((gone, back.unwrap(), on));
    }

    let end = (true, Restored::OnBranch, [branch.clone(), branch]);
    assert_eq!(ends, [end.clone(), end]);
}

// Covers: a session asked for in a worktree whose repository's remote never
// answers is refused as the daemon stops, with no worktree and no branch
// left. Otherwise the stop waits up to 30 seconds for the fetch, then for a
// checkout nobody gets.
// Owner: daemon session new (a worktree of one repository).
#[tokio::test]
async fn a_stop_ends_the_fetch_of_a_new_sessions_worktree() {
    let home = TempDir::new().unwrap();
    let (workspace, sessions) = folder_of_repositories(&home, &["api"]);
    let repository = workspace.join("api");
    let remote = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let origin = format!("git://{}/api", remote.local_addr().unwrap());
    git(&repository, &["remote", "add", "origin", &origin]);
    let query = SessionNewQuery::new(
        SessionNewParams {
            cwd: repository.clone(),
            environment: Default::default(),
            agent: None,
            setup: Default::default(),
            parent: None,
            grant: None,
            worktree: true,
        },
        /*runtime*/ None,
    );

    let tripwire = std::time::Duration::from_secs(20);
    let opening = tokio::time::timeout(tripwire, sessions.open_new(query));
    let (opened, _asked) = tokio::join!(opening, async {
        // Held open, so git waits for its answer.
        let asked = remote.accept().await.unwrap();
        sessions.begin_stop(DetachReason::DaemonStopping);
        asked
    });

    let root = &sessions.worktrees.root;
    let left = std::fs::read_dir(root).map_or(0, Iterator::count);
    assert_eq!(
        (
            opened.expect("it waited for the remote").map(drop),
            left,
            git(&repository, &["branch", "--list", "rho/*"]),
        ),
        (Err(errors::stopping()), 0, String::new())
    );
}
