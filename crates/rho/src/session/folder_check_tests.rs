use std::{
    path::Path,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;

use super::{lock, FolderChecks, Presence};

/// Longer than any look here takes: one that waited for the dead disk would
/// run into the test runner's own limit.
const TRIPWIRE: Duration = Duration::from_secs(600);

// Covers: a disk that never answers must leave the folders on other disks
// answered, its own unknown rather than gone, and hold one thread however
// many folders are on it and however often they are looked for; once it
// answers, so do its folders.
// Owner: session folder check
#[test]
fn a_dead_disk_holds_one_thread_and_no_other_answer() {
    let (revive, dead) = mpsc::channel::<()>();
    let (tell_asked, asked) = mpsc::channel();
    let (dead, tell_asked) = (Mutex::new(dead), Mutex::new(tell_asked));
    let mut checks = FolderChecks::new(
        // Over at once: only the disk itself is asked about by then.
        Duration::ZERO,
        Arc::new(move |at: &Path| {
            if at.starts_with("dead") {
                lock(&tell_asked).send(at.to_path_buf()).unwrap();
                // Answers from when `revive` is dropped.
                let _ = lock(&dead).recv();
            }
            if at.ends_with("gone") {
                Presence::Gone
            } else {
                Presence::Here
            }
        }),
    );
    let folders = ["dead/a", "dead/b", "near/here", "near/gone/deeper", "near"].map(Path::new);
    let look = |checks: &FolderChecks| {
        let looked = checks.look(folders);
        folders.map(|folder| looked.presence(folder))
    };

    let first = checks.look([Path::new("dead/a")]);
    assert_eq!(first.presence(Path::new("dead/a")), Presence::Unknown);
    assert_eq!(asked.recv_timeout(TRIPWIRE).unwrap(), Path::new("dead"));

    checks.limit = TRIPWIRE;
    let (here, gone, unknown) = (Presence::Here, Presence::Gone, Presence::Unknown);
    for _ in 0..3 {
        assert_eq!(look(&checks), [unknown, unknown, here, gone, here]);
    }
    assert_eq!(asked.try_recv().ok(), None);

    drop(revive);
    while !lock(&checks.asking).is_empty() {
        std::thread::yield_now();
    }
    assert_eq!(look(&checks), [here, here, here, gone, here]);
}
