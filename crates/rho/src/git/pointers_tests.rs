use std::ffi::OsString;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{ceilings_of, may_find};
use crate::git::test_git::git;

// Covers: a repository is one git may find from a folder below it unless
// `GIT_CEILING_DIRECTORIES` ends git's search first: at the repository's
// folder or one between, but not at the folder git starts in, and through a
// symlink only before an empty entry. Otherwise a session in a plain folder
// says its repository could not be read.
// Owner: OS/process (git)
#[test]
fn a_ceiling_ends_the_search_where_it_ends_gits() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (top, link) = (root.join("top"), root.join("link"));
    let folder = top.join("plain/sub");
    std::fs::create_dir_all(&folder).unwrap();
    git(&top, &["init", "--quiet"]);
    std::os::unix::fs::symlink(&top, &link).unwrap();
    let at = |path: &std::path::Path| path.as_os_str().to_owned();
    let after_empty = |path: &std::path::Path| {
        let mut value = OsString::from(":");
        value.push(path);
        value
    };
    // Up from the test's own folder to the root, then down to the repository.
    let up = std::env::current_dir().unwrap().canonicalize().unwrap();
    let mut relative: std::path::PathBuf = up.components().skip(1).map(|_| "..").collect();
    relative.push(top.strip_prefix("/").unwrap());
    let cases = [
        ("none", OsString::new(), true),
        ("above", at(&root), true),
        ("the repository", at(&top), false),
        ("between", at(&top.join("plain")), false),
        ("the folder itself", at(&folder), true),
        ("a symlink", at(&link), false),
        ("a symlink as written", after_empty(&link), true),
        ("after an empty one", after_empty(&top), false),
        ("relative", at(&relative), true),
    ];
    for (name, value, finds) in cases {
        let mut command = std::process::Command::new("git");
        for name in crate::git::LOCATION_ENV {
            command.env_remove(name);
        }
        let gits = command
            .env("GIT_CEILING_DIRECTORIES", &value)
            .arg("-C")
            .arg(&folder)
            .args(["rev-parse", "--git-dir"])
            .output()
            .unwrap();
        let ours = may_find(&folder, /*past_mounts*/ false, &ceilings_of(&value));
        assert_eq!((gits.status.success(), ours), (finds, finds), "{name}");
    }
}
