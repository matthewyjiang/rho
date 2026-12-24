use std::{collections::VecDeque, future::pending, sync::Mutex};

use pretty_assertions::assert_eq;

use super::*;

#[cfg(unix)]
const OUT_OF_FILES: i32 = libc::EMFILE;
#[cfg(windows)]
const OUT_OF_FILES: i32 = windows_sys::Win32::Networking::WinSock::WSAEMFILE;

/// The code of an error that is neither one connection's nor a shortage.
#[cfg(unix)]
const BROKEN: i32 = libc::EINVAL;
#[cfg(windows)]
const BROKEN: i32 = windows_sys::Win32::Networking::WinSock::WSAEINVAL;

/// What an accept fails with once this process has no file left.
pub(crate) fn out_of_files() -> io::Error {
    io::Error::from_raw_os_error(OUT_OF_FILES)
}

/// What an accept loop saw and said, each with how long after the start.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Accept,
    Out,
    Resumed,
}

type Log = Mutex<Vec<(Duration, Seen)>>;

/// A listener whose accepts give `results` in turn and then find no
/// connection waiting.
struct Scripted<'a> {
    results: VecDeque<io::Result<()>>,
    see: &'a (dyn Fn(Seen) + Sync),
}

impl Listen for Scripted<'_> {
    type Connection = ();

    async fn accept(&mut self) -> io::Result<()> {
        match self.results.pop_front() {
            Some(result) => {
                (self.see)(Seen::Accept);
                result
            }
            None => pending().await,
        }
    }
}

/// Runs an accept loop, as a server does, over a listener that gives
/// `results`. Every `interrupt` something else ends the wait for a
/// connection, as one of the daemon's connections ending does. Returns what
/// happened up to `until`, and the error that ended the loop.
async fn run(
    results: impl IntoIterator<Item = Result<(), io::Error>>,
    interrupt: Duration,
    until: Duration,
) -> (Vec<(Duration, Seen)>, Option<i32>) {
    let start = Instant::now();
    let seen = Log::default();
    let see = |what| seen.lock().unwrap().push((start.elapsed(), what));
    let mut listener = Scripted {
        results: results.into_iter().collect(),
        see: &see,
    };
    let mut accepting = Accepting::new(|notice| {
        see(match notice {
            Notice::Out(_) => Seen::Out,
            Notice::Resumed => Seen::Resumed,
        });
    });
    let mut interrupts = tokio::time::interval(interrupt);
    let error = loop {
        tokio::select! {
            biased;
            // timing-ok: the tests run on a paused clock.
            () = sleep_until(start + until) => break None,
            _ = interrupts.tick() => {}
            accepted = accepting.next(&mut listener) => if let Err(error) = accepted {
                break error.raw_os_error();
            },
        }
    };
    (seen.into_inner().unwrap(), error)
}

// Covers: a server out of files goes on, tries once per RETRY_INTERVAL
// however often its loop turns meanwhile, and says once that it is out and
// once that it takes connections again; a later shortage is said again.
// Finding no connection waiting doesn't count as taking them again.
// Owner: the shared accept rule.
#[tokio::test(start_paused = true)]
async fn a_shortage_is_waited_out_and_said_once() {
    let results = [
        Err(out_of_files()),
        Err(out_of_files()),
        Err(out_of_files()),
        Ok(()),
        Err(out_of_files()),
    ];
    let (seen, error) = run(results, RETRY_INTERVAL * 3 / 10, RETRY_INTERVAL * 10).await;
    assert_eq!(
        (seen, error),
        (
            vec![
                (Duration::ZERO, Seen::Accept),
                (Duration::ZERO, Seen::Out),
                (RETRY_INTERVAL, Seen::Accept),
                (RETRY_INTERVAL * 2, Seen::Accept),
                (RETRY_INTERVAL * 3, Seen::Accept),
                (RETRY_INTERVAL * 3, Seen::Resumed),
                (RETRY_INTERVAL * 3, Seen::Accept),
                (RETRY_INTERVAL * 3, Seen::Out),
            ],
            None,
        )
    );
}

// Covers: a connection that failed on its own is skipped without a wait, and
// a broken listener ends the loop with its error.
// Owner: the shared accept rule.
#[tokio::test(start_paused = true)]
async fn one_failed_connection_is_skipped_and_a_broken_listener_ends_the_loop() {
    let results = [
        Err(io::ErrorKind::ConnectionAborted.into()),
        Err(io::Error::from_raw_os_error(BROKEN)),
    ];
    let (seen, error) = run(results, RETRY_INTERVAL, RETRY_INTERVAL * 10).await;
    assert_eq!(
        (seen, error),
        (
            vec![
                (Duration::ZERO, Seen::Accept),
                (Duration::ZERO, Seen::Accept),
            ],
            Some(BROKEN),
        )
    );
}
