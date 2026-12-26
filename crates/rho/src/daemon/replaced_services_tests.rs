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
    let mut declined = ReplacedServices {
        declined: true,
        seen: vec![service("mcp", "a")],
        ..ReplacedServices::default()
    };
    for (service, stage) in [
        ("moved", Stage::Moved),
        (
            "both",
            Stage::Both {
                starts: 1,
                had_moved: true,
            },
        ),
        ("failed", Stage::failed("the port was taken".to_owned())),
    ] {
        declined.set(service, ([127, 0, 0, 1], 1).into(), stage);
    }

    write(&paths, &declined).unwrap();
    assert_eq!(read(&paths).unwrap(), declined);

    fs::write(path(&paths), r#"{"version": 2, "declined": "never"}"#).unwrap();
    assert!(read(&paths).is_err());
}

// Covers: a takeover that brings rho down must not do so for ever: the first
// start after it tries again, as after a reboot, and the second gives up. A
// move that is done, or failed, is no start's business.
// Owner: how far each move is (pure).
#[test]
fn a_second_start_gives_an_unfinished_move_up() {
    let address = ([127, 0, 0, 1], 8766).into();
    let mut replaced = ReplacedServices::default();
    replaced.set(
        "bridge",
        address,
        Stage::Both {
            starts: 0,
            had_moved: false,
        },
    );
    replaced.set("mcp", address, Stage::Moved);

    assert_eq!(replaced.count_start(), []);
    let given_up = replaced.count_start();
    assert_eq!(given_up.len(), 1);
    assert_eq!(given_up[0].service, "bridge");
}

// Covers: only another rho tries a failed takeover again, or every look would
// cut the old server's connections off anew.
// Owner: how far each move is (pure).
#[test]
fn a_failure_counts_only_for_the_rho_that_tried() {
    let address = ([127, 0, 0, 1], 8766).into();
    let mut replaced = ReplacedServices::default();
    replaced.set("bridge", address, Stage::failed("taken".to_owned()));
    assert_eq!(replaced.failure("bridge"), Some("taken"));
    assert_eq!(replaced.failure("mcp"), None);

    let stage = Stage::Failed {
        reason: "taken".to_owned(),
        version: "0.0.1".to_owned(),
    };
    replaced.set("bridge", address, stage);
    assert_eq!(replaced.failure("bridge"), None);
}

// Covers: setting the bridge up anew must not lose the way back to an older
// rho where the address stayed, nor bring an old address back where it did
// not. Of a move that failed, only a changed service gets another try.
// Owner: how far each move is (pure).
#[test]
fn a_changed_service_is_forgotten_unless_rho_serves_its_address() {
    let (here, elsewhere) = (([127, 0, 0, 1], 8766).into(), ([127, 0, 0, 1], 8767).into());
    let failed = || Stage::failed("taken".to_owned());
    for (stage, still_at, stays) in [
        (Stage::Moved, Some(here), true),
        (Stage::Moved, Some(elsewhere), false),
        (Stage::Moved, None, false),
        (failed(), Some(here), false),
    ] {
        let case = format!("{stage:?} {still_at:?}");
        let mut replaced = ReplacedServices::default();
        replaced.set("bridge", here, stage);
        replaced.set("mcp", here, failed());

        replaced.forget_unless_moved_to("bridge", still_at);

        let left = replaced.moves.iter().map(|there| there.service.as_str());
        let expected: &[&str] = if stays { &["bridge", "mcp"] } else { &["mcp"] };
        assert_eq!(left.collect::<Vec<_>>(), expected, "{case}");
    }
}

// Covers: a bridge that a person closed with `service off` must not start
// again, though its service was back for an older rho; one whose move never
// finished is still theirs to get back.
// Owner: how far each move is (pure).
#[test]
fn a_move_that_was_done_closes_and_an_unfinished_one_does_not() {
    let address = ([127, 0, 0, 1], 8766).into();
    let both = |had_moved| Stage::Both {
        starts: 0,
        had_moved,
    };
    let mut replaced = ReplacedServices::default();
    replaced.set("bridge", address, both(true));
    replaced.set("mcp", address, both(false));

    replaced.close_moved();

    let names = |moves: Vec<&Move>| -> Vec<String> {
        moves.iter().map(|there| there.service.clone()).collect()
    };
    assert_eq!(names(replaced.unfinished().collect()), ["mcp"]);
    assert_eq!(names(replaced.unsettled().collect()), ["bridge", "mcp"]);
}
