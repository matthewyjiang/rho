use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use pretty_assertions::assert_eq;

use super::{lock, Disk, FolderChecks, Look, Presence, ASKS_PER_DISK};

/// Longer than any look here takes: one that waited for the dead disk would
/// run into the test runner's own limit.
const TRIPWIRE: Duration = Duration::from_secs(600);

/// Which folders of the dead disk, `dead`, don't answer.
#[derive(Clone, Copy, Debug)]
enum Hangs {
    /// All of it.
    Disk,
    /// Those in it: the system remembers the top one.
    Inside,
}

#[cfg(unix)]
fn disks() -> (Disk, Disk) {
    (Disk(1), Disk(2))
}

#[cfg(not(unix))]
fn disks() -> (Disk, Disk) {
    (Disk("near".into()), Disk("dead".into()))
}

// Covers: a disk that never answers must leave the folders on other disks
// answered, its own unknown rather than gone, and hold a bounded number of
// threads however many folders are on it and however often they are looked
// for, also when its top folder still answers, while one of it that a client
// names is asked about all the same; once it answers, so do its folders.
// Owner: session folder check
#[test]
fn a_dead_disk_holds_few_threads_and_no_other_answer() {
    for (hangs, held) in [(Hangs::Disk, 1), (Hangs::Inside, ASKS_PER_DISK)] {
        let (revive, dead) = mpsc::channel::<()>();
        let (tell_asked, asked) = mpsc::channel();
        let (dead, tell_asked) = (Mutex::new(dead), Mutex::new(tell_asked));
        let checks = FolderChecks::new(
            TRIPWIRE,
            Arc::new(move |at: &Path| {
                let (near, far) = disks();
                let on_dead = at.starts_with("dead");
                let answers = [Path::new("dead"), Path::new("dead/alive")].contains(&at);
                if on_dead && (matches!(hangs, Hangs::Disk) || !answers) {
                    lock(&tell_asked).send(at.to_path_buf()).unwrap();
                    // Answers from when `revive` is dropped.
                    let _ = lock(&dead).recv();
                }
                let presence = if at.ends_with("gone") {
                    Presence::Gone
                } else {
                    Presence::Here
                };
                (presence, Some(if on_dead { far } else { near }))
            }),
        );
        let on_dead: Vec<PathBuf> = (0..ASKS_PER_DISK * 3)
            .map(|n| format!("dead/{n}").into())
            .collect();
        let near = ["near/here", "near/gone/deeper", "near"].map(PathBuf::from);
        let folders: Vec<&Path> = on_dead.iter().chain(&near).map(PathBuf::as_path).collect();
        let expected = |of_dead| {
            let near = [Presence::Here, Presence::Gone, Presence::Here];
            [vec![of_dead; on_dead.len()], near.to_vec()].concat()
        };
        let look = |checks: &FolderChecks| {
            let looked = checks.look(folders.iter().copied(), Look::Some);
            folders
                .iter()
                .map(|folder| looked.presence(folder))
                .collect::<Vec<_>>()
        };

        std::thread::scope(|scope| {
            // This one waits for the disk until it answers.
            let waits = scope.spawn(|| {
                let looked = checks.look(on_dead.iter().map(PathBuf::as_path), Look::Some);
                on_dead
                    .iter()
                    .all(|at| looked.presence(at) == Presence::Here)
            });
            for _ in 0..held {
                asked.recv_timeout(TRIPWIRE).unwrap();
            }
            // As once it gave up.
            *lock(&checks.looking) = false;
            for _ in 0..3 {
                assert_eq!(look(&checks), expected(Presence::Unknown), "{hangs:?}");
            }
            let alive = Path::new("dead/alive");
            let alive = [Look::Some, Look::Named]
                .map(|look| checks.look([alive], look).presence(alive));
            let named = match hangs {
                Hangs::Disk => Presence::Unknown,
                Hangs::Inside => Presence::Here,
            };
            assert_eq!(alive, [Presence::Unknown, named], "{hangs:?}");
            assert_eq!(asked.try_recv().ok(), None, "{hangs:?}");

            drop(revive);
            assert!(waits.join().unwrap(), "{hangs:?}");
        });
        assert_eq!(look(&checks), expected(Presence::Here), "{hangs:?}");
    }
}

// Covers: a folder with many others in it, on a disk that answers at once,
// must not take a thread for each of them.
// Owner: session folder check
#[test]
fn many_folders_on_a_fast_disk_share_a_few_threads() {
    let threads = Arc::new(Mutex::new(HashSet::new()));
    let asked_by = Arc::clone(&threads);
    let checks = FolderChecks::new(
        TRIPWIRE,
        Arc::new(move |_: &Path| {
            lock(&asked_by).insert(std::thread::current().id());
            (Presence::Here, Some(disks().0))
        }),
    );
    let folders: Vec<PathBuf> = (0..500).map(|n| format!("near/{n}").into()).collect();

    let looked = checks.look(folders.iter().map(PathBuf::as_path), Look::Some);

    assert!(folders
        .iter()
        .all(|folder| looked.presence(folder) == Presence::Here));
    let used = lock(&threads).len();
    assert!(used <= ASKS_PER_DISK, "{used} threads");
}
