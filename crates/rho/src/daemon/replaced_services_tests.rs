use pretty_assertions::assert_eq;
use rho_protocol::OldServiceState;

use super::*;

fn service(name: &str, reason: &str) -> OldService {
    OldService::new(name, "127.0.0.1:1", OldServiceState::left(reason))
}

// Covers: the list can change between a client's reading it and the person's
// closing the notice; what they were not shown must stay unseen, or nobody is
// ever told of it.
// Owner: what a person saw of the old services (pure).
#[test]
fn only_what_was_shown_or_seen_before_counts_as_seen() {
    let (bridge, mcp) = (service("bridge", "a"), service("mcp", "a"));
    let (changed, new) = (service("mcp", "b"), service("other", "a"));
    let mut replaced = ReplacedServices {
        seen: vec![bridge.clone(), service("gone", "a")],
        ..ReplacedServices::default()
    };

    replaced.mark_seen(&[bridge.clone(), changed, new.clone()], &[mcp, new.clone()]);

    assert_eq!(replaced.seen, [bridge, new]);
}

// Covers: that a person turned the service off must outlast the daemon, or
// rho turns it on again by itself; and a later rho's file is refused, not
// read as nobody having decided.
// Owner: the file of the services rho's own replaces.
#[test]
fn a_persons_no_is_read_again_and_a_later_file_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::resolve(root.path(), |_| None).unwrap();
    assert_eq!(read(&paths).unwrap(), ReplacedServices::default());
    let declined = ReplacedServices {
        declined: true,
        seen: vec![service("mcp", "a")],
    };

    write(&paths, &declined).unwrap();
    assert_eq!(read(&paths).unwrap(), declined);

    fs::write(path(&paths), r#"{"version": 2, "declined": "never"}"#).unwrap();
    assert!(read(&paths).is_err());
}
