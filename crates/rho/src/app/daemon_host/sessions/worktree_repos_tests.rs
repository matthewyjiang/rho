use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{WorktreeDeletion, WorktreeToDelete};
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

/// A new repository with one commit on `main` at `path`.
fn repository_at(path: &Path) -> PathBuf {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(path.join("shared.txt"), "base").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "--quiet", "-m", "base"]);
    crate::paths::canonicalize(path).unwrap()
}

/// Adds worktrees for a session in `workspace` with the repositories `named`,
/// as the daemon found them there.
async fn add_named(
    sessions: &Sessions,
    workspace: &Path,
    found: Option<&Found>,
    named: &[&str],
) -> Result<ForSession, RpcError> {
    let look = sessions.folder_repos().look(sessions.forges(), workspace);
    let found = match found {
        Some(found) => found.clone(),
        None => look.await,
    };
    let named: Vec<String> = named.iter().map(|name| (*name).to_owned()).collect();
    let chosen = choose(workspace, &found, &named, &Workspaces::Any).await?;
    let root = &sessions.worktrees.root;
    let opened_in = Workspace::parse("cwd", workspace).unwrap();
    let stopping = CancellationToken::new();
    Ok(add(
        root,
        &opened_in,
        chosen,
        Start::Head,
        Allowed::Nothing,
        &stopping,
    )
    .await?)
}

// Covers: a list of repositories rho can't add a worktree of each of, and
// none for a folder of several, is refused as the caller's mistake, saying
// what to name instead, before anything is made; so is one outside the folders
// the session may work in, or whose files git keeps elsewhere. Otherwise an
// agent guesses, one call at a time, half a session's worktrees are there, or
// it reads a repository it may not.
// Owner: daemon session worktrees (which repositories).
#[tokio::test]
async fn a_list_rho_cant_take_is_refused_saying_what_to_name() {
    let home = TempDir::new().unwrap();
    let (work, sessions) = folder_of_repositories(&home, &["api", "docs", "src/web"]);
    let feature = ["worktree", "add", "--quiet", "-b", "feature", "../feature"];
    git(&work.join("api"), &feature);
    let far = work.parent().unwrap().join("far");
    let [own, api] = ["own", "api"].map(|name| repository_at(&far.join(name)));
    // A repository `src`, in whose worktree that of `src/web` would lie.
    let src = repository_at(&far.join("other/src"));
    for folder in [own.join("sub"), far.join("empty")] {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(far.join("file"), "").unwrap();
    let elsewhere_kept = repository_at(&far.join("elsewhere-kept"));
    git(&elsewhere_kept, &["config", "core.worktree", "../../own"]);
    let at = |path: &Path| path.display().to_string();
    let (ws, sub) = (at(&work), at(&own.join("sub")));
    let elsewhere = "name one elsewhere by its absolute path";
    let cases = [
        (
            "none of several",
            &work,
            vec![],
            format!(
                "{ws} holds 4 repositories: api, docs, feature, src/web; name the ones to add a \
                 worktree of"
            ),
        ),
        (
            "a wrong name",
            &work,
            vec!["api".to_owned(), "web".to_owned()],
            format!(
                "{ws} holds no repository at `web`, only api, docs, feature, src/web; {elsewhere}"
            ),
        ),
        (
            "a name where there is none",
            &far.join("empty"),
            vec!["api".to_owned()],
            format!(
                "{} holds no repositories; {elsewhere}",
                at(&far.join("empty"))
            ),
        ),
        (
            "a name in a repository",
            &own.join("sub"),
            vec!["api".to_owned()],
            format!(
                "{sub} is in the repository {}, which gets a worktree anyway; name another one \
                 by its absolute path, not as `api`",
                at(&own)
            ),
        ),
        (
            "in a repository whose files are elsewhere",
            &elsewhere_kept,
            vec![at(&api)],
            format!(
                "git keeps the files of the repository at {} in {}, not there; start the \
                 session in that folder",
                at(&elsewhere_kept),
                at(&own)
            ),
        ),
        (
            "inside a repository",
            &work,
            vec![sub.clone()],
            format!("{sub} is inside the repository {}; name that", at(&own)),
        ),
        (
            "in no repository",
            &work,
            vec![at(&far.join("empty"))],
            format!(
                "{} is in no git repository; name a repository's folder",
                at(&far.join("empty"))
            ),
        ),
        (
            "a file",
            &work,
            vec![at(&far.join("file"))],
            format!(
                "{} is a file; name a repository's folder",
                at(&far.join("file"))
            ),
        ),
        (
            "another computer",
            &work,
            vec!["//server/share/rho".to_owned()],
            "//server/share/rho names another computer; name a repository on this one".to_owned(),
        ),
        (
            "two checkouts of one",
            &work,
            vec!["api".to_owned(), "feature".to_owned()],
            format!(
                "{} and {} are checkouts of one repository, and a worktree of each would make \
                 the same branch in it: leave one of them out",
                at(&work.join("api")),
                at(&work.join("feature"))
            ),
        ),
        (
            "two at one place",
            &work,
            vec!["api".to_owned(), at(&api)],
            format!(
                "the worktrees of {} and {} would be at one place, `api` and `api`; name them \
                 for separate sessions",
                at(&work.join("api")),
                at(&api)
            ),
        ),
        (
            "one inside another",
            &work,
            vec!["src/web".to_owned(), at(&src)],
            format!(
                "the worktrees of {} and {} would be one inside the other, `src/web` and `src`; \
                 name them for separate sessions",
                at(&work.join("src").join("web")),
                at(&src)
            ),
        ),
    ];

    let mut refused = Vec::new();
    for (case, workspace, named, _) in &cases {
        let named: Vec<&str> = named.iter().map(String::as_str).collect();
        let added = add_named(&sessions, workspace, None, &named).await;
        let error = added.err().map(|error| (error.error_code(), error.message));
        refused.push((*case, error));
    }

    let allowed = Workspaces::Only(vec![work.clone()]);
    let outside = choose(&work, &Found::InRepo, &[at(&own)], &allowed).await;

    let made = std::fs::read_dir(&sessions.worktrees.root).map_or(0, Iterator::count);
    let expected =
        cases.map(|(case, _, _, message)| (case, Some((Some(ErrorCode::InvalidParams), message))));
    assert_eq!((refused, made), (expected.to_vec(), 0));
    assert_eq!(
        outside.err().map(|error| error.message),
        Some(format!(
            "{} is outside the folders this session may work in; name a repository in one of them",
            at(&own)
        ))
    );
}

// Covers: where each worktree is and which repository it is of, and where the
// session works, for a folder of repositories with one from elsewhere, and
// for a folder in a repository, whose own always gets one, named or not,
// first, and alone is a worktree as without a list; one named twice, through
// a link too, gets one. Otherwise a session works in the wrong checkout, or a
// person's.
// Owner: daemon session worktrees (what is added).
#[tokio::test]
async fn each_repository_named_gets_a_worktree_at_its_place() {
    let home = TempDir::new().unwrap();
    let (work, sessions) = folder_of_repositories(&home, &["api", "docs", "src/web"]);
    let far = work.parent().unwrap().join("far");
    let [own, site] = ["own", "site"].map(|name| repository_at(&far.join(name)));
    std::fs::create_dir(own.join("sub")).unwrap();
    #[cfg(unix)]
    let again = {
        std::os::unix::fs::symlink(&site, far.join("link")).unwrap();
        far.join("link")
    };
    #[cfg(not(unix))]
    let again = site.clone();
    let [own_at, site_at, again] = [&own, &site, &again].map(|path| path.to_str().unwrap());
    let cases = [
        (
            &work,
            vec!["src/web", "api", site_at, "api", again],
            vec![
                (work.join("src/web"), "src/web"),
                (work.join("api"), "api"),
                (site.clone(), "site"),
            ],
            "",
        ),
        (
            &own.join("sub"),
            vec![again, own_at],
            vec![(own.clone(), "own"), (site.clone(), "site")],
            "own/sub",
        ),
        (
            &own.join("sub"),
            vec![own_at],
            vec![(own.clone(), "")],
            "sub",
        ),
    ];

    for (workspace, named, each, works_in) in cases {
        let added = add_named(&sessions, workspace, None, &named).await.unwrap();

        let SessionWorktree {
            path,
            branch,
            origin,
        } = &added.made.worktree;
        let place = |at: &Path| at.strip_prefix(path).unwrap().to_owned();
        let found = added.made.each().await.unwrap().into_iter().map(|one| {
            let on = git(&one.path, &["branch", "--show-current"]);
            (
                one.repository.clone(),
                place(&one.path),
                one.branch.clone(),
                on,
            )
        });
        let expected = each.into_iter().map(|(repository, place)| {
            (
                repository,
                PathBuf::from(place),
                branch.clone(),
                branch.clone(),
            )
        });
        assert_eq!(
            (
                found.collect::<Vec<_>>(),
                place(added.workspace.path()),
                origin
            ),
            (expected.collect(), PathBuf::from(works_in), workspace),
            "{named:?}"
        );
    }
}

// Covers: a session in one of its worktrees gets the others as added
// directories, and one its client asked for in a repository that got a
// worktree becomes the same place there, or goes where that isn't, while
// others stay; without others nothing changes. Otherwise it can't work in
// them, or edits the original.
// Owner: daemon session worktrees (its added directories).
#[tokio::test]
async fn no_added_directory_leads_to_an_original() {
    let home = TempDir::new().unwrap();
    let (work, sessions) = folder_of_repositories(&home, &["own", "site"]);
    let (own, site) = (work.join("own"), work.join("site"));
    std::fs::create_dir(site.join("docs")).unwrap();
    std::fs::write(site.join("docs/a.md"), "a").unwrap();
    git(&site, &["add", "."]);
    git(&site, &["commit", "--quiet", "-m", "docs"]);
    std::fs::create_dir(site.join("untracked")).unwrap();
    let asked = [
        site.join("docs"),
        site.join("untracked"),
        own.clone(),
        work.clone(),
    ];
    let site_at = site.to_str().unwrap();

    let both = add_named(&sessions, &own, None, &[site_at]).await.unwrap();
    let alone = add_named(&sessions, &own, None, &[]).await.unwrap();

    let folder = &both.made.worktree.path;
    assert_eq!(
        (
            both.added_dirs(asked.to_vec()),
            alone.added_dirs(asked.to_vec())
        ),
        (
            vec![
                folder.join("site/docs"),
                folder.join("own"),
                work.clone(),
                folder.join("site")
            ],
            asked.to_vec()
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
    let one = Found::Folder {
        repos: repos.clone(),
        cut_short: Some(CutShort::Walking),
    };
    let unread = std::iter::once(workspace.join("api")).collect();
    let all = Found::Folder {
        repos,
        cut_short: Some(CutShort::Reading { unread }),
    };
    let in_api = workspace.join("api");
    let api_at = in_api.to_str().unwrap();
    let mut ended = Vec::new();
    for (folder, found, named) in [
        (&workspace, &none, &["api"][..]),
        (&workspace, &none, &[]),
        (&in_api, &none, &[]),
        (&workspace, &none, &[api_at]),
        (&workspace, &all, &[]),
        (&workspace, &one, &["api"]),
        (&workspace, &one, &["web"]),
        (&workspace, &one, &[]),
    ] {
        let added = add_named(&sessions, folder, Some(found), named).await;
        ended.push(added.map(|_| ()).map_err(|error| error.message));
    }

    let cut = cut(&workspace);
    assert_eq!(
        ended,
        [
            Err(format!("{cut} before it found one at `api`")),
            Err(cut_short_unnamed(&workspace).message),
            Ok(()),
            Ok(()),
            Ok(()),
            Ok(()),
            Err(format!("{cut} before it found one at `web`")),
            Err(cut_short_unnamed(&workspace).message),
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
    let root = &sessions.worktrees.root;

    let refused = add_named(&sessions, &workspace, None, &["src", "src/web"]).await;
    let refused = refused.err().and_then(|error| error.error_code());
    let outer = add_named(&sessions, &workspace, None, &[]).await;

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
// takes, each whole, and one the session gets back on its branch where it
// works, with only the job's worktree kept of how it was made: of repositories
// its workspace holds, and of the one its workspace is in with another from
// elsewhere. Otherwise rho makes folders it can't remove, or loses them.
// Owner: daemon session worktrees (what is made is what cleanup takes).
#[tokio::test]
async fn a_folder_made_for_a_session_is_removed_deleted_and_brought_back() {
    for (works_in, names, places) in [
        ("", ["api", "src/web"], ["api", "src/web"]),
        ("api/new", ["src/web", "api"], ["web", "api"]),
    ] {
        let home = TempDir::new().unwrap();
        let (holds, sessions) = folder_of_repositories(&home, &["api", "src/web"]);
        let mut named = names.map(str::to_owned);
        let mut workspace = holds.clone();
        if !works_in.is_empty() {
            workspace = holds.join(works_in);
            std::fs::create_dir(&workspace).unwrap();
            named = names.map(|name| holds.join(name).to_str().unwrap().to_owned());
        }
        let named = named.each_ref().map(String::as_str);
        let added = add_named(&sessions, &workspace, None, &named)
            .await
            .unwrap();
        let (folder, branch) = (
            added.made.worktree.path.clone(),
            added.made.worktree.branch.clone(),
        );
        let works_at = added.workspace.path().to_owned();
        let session = rho_sdk::SessionId::new();
        let record = JobRecord {
            worktrees_of: added.made.repos().to_vec(),
            worktree: Some(added.made.worktree),
            ..JobRecord::new_session(JobId::generate(), works_at.clone(), session)
        };
        sessions.jobs.register(record).unwrap();
        drop(added.opening);

        let mut ends = Vec::new();
        for deletes in [false, true] {
            if deletes {
                let listed = sessions.list_worktree_folders(/*measure*/ false).await;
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
            let on = places.map(|name| git(&folder.join(name), &["branch", "--show-current"]));
            ends.push((gone, back.unwrap(), on, works_at.is_dir()));
        }

        let on = [branch.clone(), branch];
        let end = (true, Restored::OnBranch, on, true);
        assert_eq!(ends, [end.clone(), end], "{works_in}");
    }
}
