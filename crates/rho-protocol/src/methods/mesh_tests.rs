use pretty_assertions::assert_eq;
use serde_json::json;

use super::{DaemonId, InvalidDaemonId};

// Covers: a daemon id read from a peer or a file is a UUID, kept
// lowercase so two spellings of one daemon's id compare equal; anything
// else is refused at decoding, not carried on as a name.
// Owner: protocol parsing.
#[test]
fn a_daemon_id_is_a_hyphenated_uuid_kept_lowercase() {
    let cases = [
        (
            "67e55044-10b1-426f-9247-bb680e5fe0c8",
            Ok("67e55044-10b1-426f-9247-bb680e5fe0c8"),
        ),
        (
            "67E55044-10B1-426F-9247-BB680E5FE0C8",
            Ok("67e55044-10b1-426f-9247-bb680e5fe0c8"),
        ),
        ("67e5504410b1426f9247bb680e5fe0c8", Err(())),
        ("67e55044-10b1-426f-9247-bb680e5fe0c", Err(())),
        ("67e55044-10b1-426f-9247-bb680e5fe0cg", Err(())),
        ("67e55044_10b1_426f_9247_bb680e5fe0c8", Err(())),
        ("workstation", Err(())),
        ("", Err(())),
    ];
    for (input, expected) in cases {
        let parsed = serde_json::from_value::<DaemonId>(json!(input))
            .map(|id| id.to_string())
            .map_err(|_| ());
        assert_eq!(parsed.as_deref(), expected.as_deref(), "{input:?}");
    }
    assert_eq!(
        DaemonId::new("workstation"),
        Err(InvalidDaemonId("workstation".to_owned()))
    );
}
