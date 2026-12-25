use pretty_assertions::assert_eq;

use super::*;

// Covers: a server that restarts while the daemon looks is missing for one
// look, which must not be told; a settled answer, a failure too, is asked for
// again only after a change or the interval, so a machine with one broken
// file does not ask its service manager every minute.
// Owner: when old servers are looked for again (pure).
#[test]
fn what_two_looks_found_counts_until_something_changes() {
    let files = |changed: u64| -> Files {
        let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(changed);
        vec![("note".into(), Some(changed))]
    };
    let started = Instant::now();
    let mut looks = Looks::<Result<u8, &str>>::default();
    let mut at = Duration::ZERO;
    let mut told = Vec::new();
    for (after, changed, found) in [
        (60, 1, Ok(1)),
        (60, 1, Ok(1)),
        (60, 1, Ok(9)), // settled: not asked
        (60, 2, Ok(0)), // it restarts
        (60, 3, Ok(1)),
        (60, 3, Ok(1)),
        (600, 3, Ok(2)), // something no file tells
        (60, 3, Ok(2)),
        (60, 4, Err("damaged")),
        (60, 4, Err("damaged")),
        (60, 4, Ok(9)), // a failure settles too
    ] {
        at += Duration::from_secs(after);
        let (now, files) = (started + at, files(changed));
        told.push(if looks.must_ask(&files, now) {
            looks.found(files, now, found).copied()
        } else {
            Some(Err("not asked"))
        });
    }
    let not_asked = Some(Err("not asked"));
    assert_eq!(
        told,
        [
            None,
            Some(Ok(1)),
            not_asked,
            None,
            None,
            Some(Ok(1)),
            None,
            Some(Ok(2)),
            None,
            Some(Err("damaged")),
            not_asked,
        ]
    );
}
