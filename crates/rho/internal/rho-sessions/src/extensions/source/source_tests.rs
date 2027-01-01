use std::fs;

use pretty_assertions::assert_eq;

use super::{repository, resolve, Resolved};
use crate::git::test_git::git;

// Covers: a selected name resolves to the reviewed commit, not an unrelated
// nested script, symlink target or the tip of another branch.
// Owner: extension package resolution.
#[test]
fn selecting_a_repository_extension_pins_its_file_and_commit() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-b", "main"]);
    fs::create_dir(root.join("tools")).unwrap();
    fs::write(root.join("tools/extension.star"), "package").unwrap();
    fs::write(root.join("tools/helper.star"), "helper").unwrap();
    fs::write(root.join("demo.star"), "reviewed").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("tools", root.join("alias")).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-m", "first"]);
    let commit = git(root, &["rev-parse", "HEAD"]);
    git(root, &["tag", "v1"]);
    fs::write(root.join("demo.star"), "later").unwrap();
    git(root, &["commit", "-am", "second"]);

    let url = url::Url::from_directory_path(root).unwrap();
    let from_repo = |path: Option<&str>| resolve(None, url.as_str(), path, Some("v1"));
    let Resolved::Select(names) = from_repo(None).unwrap() else {
        panic!("expected a choice of packages")
    };
    assert_eq!(names, ["demo", "tools"]);
    let Resolved::Package(package) = from_repo(Some(&names[0])).unwrap() else {
        panic!("expected the selected package")
    };
    assert_eq!(fs::read_to_string(package.path).unwrap(), "reviewed");
    assert_eq!(package.install.path.as_deref(), Some("demo.star"));
    assert_eq!(package.install.commit, Some(commit));
    #[cfg(unix)]
    assert!(from_repo(Some("alias/helper.star")).is_err());
}

// Covers: credentials must not reach Git, errors or receipts, and selectors
// must stay inside the checkout even when supplied by another client.
// Owner: extension source syntax.
#[test]
fn rejects_unsafe_repository_requests_before_fetch() {
    for source in [
        "https://secret@example.org/repo",
        "https://git:secret@example.org/repo",
        "https://example.org/repo?token=secret",
        "ssh://git:secret@example.org/repo",
        "https://github.com/owner/repo/tree/main/package",
        "https://github.com/owner/repo/blob/main/demo.star",
    ] {
        let error = repository::parse(source, None, None).unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }
    for path in [
        "../demo",
        "folder/../demo",
        "/demo",
        "C:\\demo",
        ".git/config",
    ] {
        assert!(repository::parse("owner/repo", Some(path), None).is_err());
    }
}
