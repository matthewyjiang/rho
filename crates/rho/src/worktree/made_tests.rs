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
    let home = rho_other_agents::paths::canonicalize(home.path()).unwrap();
    let at = |place: &str| home.join(place);
    for repository in ["made/api", "made/new", "planted"] {
        std::fs::create_dir_all(at(repository).join(".git")).unwrap();
    }
    let made = |path: &str, origin: &str, repos: &[&str]| {
        let worktree = SessionWorktree {
            branch: "rho/made".to_owned(),
            path: at(path),
            origin: at(origin),
        };
        let repos = repos.iter().map(PathBuf::from).collect();
        Made::recorded(worktree, repos).unwrap().remember();
    };
    made("made", "work", &["api"]);
    made("again", "made", &["api"]);
    made("planted", "work", &["api"]);
    // As git links a worktree it keeps in a repository elsewhere.
    for folder in ["single", "record", "work"] {
        std::fs::create_dir_all(at(folder)).unwrap();
    }
    let gitdir = format!("gitdir: {}\n", at("record").display());
    std::fs::write(at("single/.git"), gitdir).unwrap();
    let named = format!("{}\n", at("single/.git").display());
    std::fs::write(at("record/gitdir"), named).unwrap();
    made("single", "repository", &[]);
    // Recorded by a rho that did not say of what.
    made("unsaid", "work", &[]);

    let cases = [
        ("made", vec!["work"]),
        ("made/notes", vec!["work/notes"]),
        ("again", vec!["work"]),
        ("planted", vec!["work"]),
        ("made/api/src", vec!["made/api", "made/api/src"]),
        ("made/new", vec!["made/new"]),
        ("single", vec!["single"]),
        ("unsaid", vec!["work"]),
    ];
    let found = cases
        .each_ref()
        .map(|(cwd, _)| (*cwd, project_ancestor_dirs(&at(cwd))));
    assert_eq!(
        found,
        cases.map(|(cwd, dirs)| (cwd, dirs.into_iter().map(at).collect()))
    );
}
