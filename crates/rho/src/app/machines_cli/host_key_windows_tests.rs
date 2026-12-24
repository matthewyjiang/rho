use std::{fs, os::windows::fs::symlink_file};

use pretty_assertions::assert_eq;

use super::{append, open};

/// `ERROR_PRIVILEGE_NOT_HELD`: an account that may not make links.
const MAY_NOT_LINK: i32 = 1314;

// Covers: on Windows, saving a key creates the file and its folder, keeps
// every line that was there, one without an end included, and is refused
// through a link, whose target stays as it was.
// Owner: the ssh host key check.
#[test]
fn a_line_is_added_to_the_file_itself() {
    let home = tempfile::tempdir().unwrap();
    let known_hosts = home.path().join(".ssh").join("known_hosts");
    for line in ["first t k", "second t k"] {
        append(&mut open(&known_hosts).unwrap().0, line).unwrap();
    }
    let saved = || fs::read_to_string(&known_hosts).unwrap();
    assert_eq!(saved(), "first t k\nsecond t k\n");

    fs::write(&known_hosts, "unfinished t k").unwrap();
    append(&mut open(&known_hosts).unwrap().0, "next t k").unwrap();
    assert_eq!(saved(), "unfinished t k\nnext t k\n");

    let target = home.path().join("shared");
    fs::write(&target, "").unwrap();
    fs::remove_file(&known_hosts).unwrap();
    match symlink_file(&target, &known_hosts) {
        Err(error) if error.raw_os_error() == Some(MAY_NOT_LINK) => return,
        linked => linked.unwrap(),
    }
    assert!(open(&known_hosts).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "");
}
