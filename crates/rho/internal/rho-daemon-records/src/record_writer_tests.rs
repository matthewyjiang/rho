use std::{
    io,
    sync::{
        mpsc::{self, RecvTimeoutError},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use pretty_assertions::assert_eq;

use super::RecordWriter;

/// Bounds a failure: how long a write hangs that nobody lets go.
const HANGS_AT_MOST: Duration = Duration::from_secs(20);

// Covers: a disk that takes no write at all, flushed or not, as with a full
// journal, keeps a stop past its limit waiting for a record, or for all of
// them, or as it lets the writer go: the daemon then never exits.
// Owner: record writer.
#[test]
fn a_stop_waits_for_no_write_that_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let writer = RecordWriter::open(dir.path().join("jobs"), "test-records").unwrap();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let (gave_up, gives_up) = mpsc::channel();
    // Called for each write of a file, flushed or not.
    let contents = Arc::new(move || {
        let held = released.lock().unwrap().recv_timeout(HANGS_AT_MOST);
        if held == Err(RecvTimeoutError::Timeout) {
            let _ = gave_up.send(());
        }
        Ok(b"{}".to_vec())
    });
    writer.queue("one.json".into(), Some(contents.clone()));
    writer.queue("two.json".into(), Some(contents));

    writer.limit_waits(Instant::now());
    let saved = writer.saved("one.json").map_err(|error| error.kind());
    writer.all_saved();
    drop(writer);

    let hung_on = gives_up.try_recv().is_ok();
    drop(release);
    assert_eq!((saved, hung_on), (Err(io::ErrorKind::TimedOut), false));
}
