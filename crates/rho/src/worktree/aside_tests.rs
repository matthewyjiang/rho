use std::path::Path;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;

// Covers: a daemon that starts reads from a folder's name alone whether an
// earlier delete is to be undone or finished, and for which worktree, also
// one whose own name has dashes; no name a worktree gets reads as either.
// Owner: deleting a worktree (names of the folders set aside).
#[test]
fn a_folder_set_aside_says_what_it_was() {
    let root = Path::new("worktrees");
    let name = "my-repo-1234abcd";
    let parsed = |path: &Path| Aside::parse(path.file_name().unwrap().to_str().unwrap());

    assert_eq!(
        [
            parsed(&Aside::checking(root, name)),
            parsed(&Aside::deleted(root, name)),
            parsed(&Aside::forgotten(&Aside::deleted(root, name)).unwrap()),
            parsed(&root.join(name)),
            parsed(&root.join(".rho-something")),
        ],
        [
            Some(Aside::Checking { name: name.into() }),
            Some(Aside::Deleted { name: name.into() }),
            Some(Aside::Forgotten),
            None,
            None,
        ]
    );
}

// Covers: deleting a worktree's files deletes read-only ones and those in
// read-only folders, as Go's module cache has, and what a symlink leads to
// stays.
// Owner: deleting a worktree (its files).
#[test]
fn removing_a_tree_takes_read_only_files_and_stops_at_symlinks() {
    let home = TempDir::new().unwrap();
    let outside = home.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("kept.txt"), "kept").unwrap();
    let tree = home.path().join("tree");
    let cache = tree.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let locked = cache.join("locked.txt");
    std::fs::write(&locked, "read-only").unwrap();
    let read_only = |path: &Path| {
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(path, permissions).unwrap();
    };
    read_only(&locked);
    read_only(&cache);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();

    remove_tree(&tree, &|| false).unwrap();

    assert_eq!(
        (
            tree.exists(),
            std::fs::read_to_string(outside.join("kept.txt")).unwrap()
        ),
        (false, "kept".to_owned())
    );
}
