use std::{fs::File, io::ErrorKind, time::Duration};

use super::FileLock;

// Covers: a lock is refused as busy while someone holds it, alone or shared,
// and is free once that holder drops it, also while a child that is just
// starting still shares the open file
// Owner: file lock
#[test]
fn a_lock_is_busy_until_its_holder_drops_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.lock");
    let open = || {
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap()
    };

    for hold in [FileLock::acquire, FileLock::acquire_shared] {
        let file = open();
        // What the child has between its fork and its own program.
        let inherited = file.try_clone().unwrap();
        let holder = hold(file).unwrap();
        for refused in [
            FileLock::try_acquire(open()),
            FileLock::acquire_with_retry(open(), /*attempts*/ 2, Duration::ZERO),
        ] {
            assert_eq!(refused.unwrap_err().kind(), ErrorKind::WouldBlock);
        }

        drop(holder);
        FileLock::acquire_with_retry(open(), /*attempts*/ 0, Duration::ZERO).unwrap();
        drop(inherited);
    }
}
