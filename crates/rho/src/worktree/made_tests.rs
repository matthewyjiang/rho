use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::workspace::project_ancestor_dirs;

// Covers: project files in a folder of worktrees are looked for in the folder
// it was asked for, at the same place, also through a folder of worktrees
// that one is itself and after an agent made the new folder a repository; in
// a worktree in it, or another repository there, and in a single worktree,
// they are its own. Otherwise a session there runs without its workspace's
// rules, or with ones its agent wrote.
// Owner: the worktrees rho made (whose project files apply).
#[test]
fn a_folder_of_worktrees_stands_for_the_folder_it_was_asked_for() {
    let home = TempDir::new().unwrap();
    let at = |place: &str| home.path().join(place);
    for repository in ["made/api", "made/new", "single", "planted"] {
        std::fs::create_dir_all(at(repository).join(".git")).unwrap();
    }
    let made = |path: &str, origin: &str, repos: &[&str]| {
        let worktree = SessionWorktree {
            branch: "rho/made".to_owned(),
            path: at(path),
            origin: at(origin),
        };
        let repos: Vec<_> = repos.iter().map(PathBuf::from).collect();
        remember(&worktree, &repos);
    };
    made("made", "work", &["api"]);
    made("again", "made", &["api"]);
    made("planted", "work", &["api"]);
    made("single", "repository", &[]);

    let cases = [
        ("made", vec!["work"]),
        ("made/notes", vec!["work/notes"]),
        ("again", vec!["work"]),
        ("planted", vec!["work"]),
        ("made/api/src", vec!["made/api", "made/api/src"]),
        ("made/new", vec!["made/new"]),
        ("single", vec!["single"]),
    ];
    let found = cases
        .each_ref()
        .map(|(cwd, _)| (*cwd, project_ancestor_dirs(&at(cwd))));
    assert_eq!(
        found,
        cases.map(|(cwd, dirs)| (cwd, dirs.into_iter().map(at).collect()))
    );
}
