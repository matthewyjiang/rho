use std::io::ErrorKind::{NotFound, PermissionDenied};

use pretty_assertions::assert_eq;

use super::read_during_save;

// Covers: discovery treats a brief gap in a save as deletion of a hooks file.
// Owner: Windows hook discovery
#[test]
fn only_a_file_just_seen_gets_a_second_look_when_missing() {
    for (present, first, second, expected) in [
        (true, NotFound, Ok("new"), Ok("new")),
        (true, NotFound, Err(NotFound), Err(NotFound)),
        (false, NotFound, Ok("new"), Err(NotFound)),
        (true, PermissionDenied, Ok("new"), Err(PermissionDenied)),
    ] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("hooks.toml");
        if present {
            std::fs::write(&path, "old").unwrap();
        }
        let mut reads = [Err(first), second].into_iter();
        let result = read_during_save(&path, || {
            reads.next().unwrap().map(String::from).map_err(Into::into)
        });
        assert_eq!(result.as_deref().map_err(std::io::Error::kind), expected);
    }
}
