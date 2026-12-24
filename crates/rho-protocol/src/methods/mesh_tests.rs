use pretty_assertions::assert_eq;
use serde_json::json;

use super::{DaemonId, InvalidDaemonId, LinkGrant, MeshGrantResponse, MeshGrantSetParams};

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

// Covers: a grant field this rho does not know, such as a newer rho's
// narrowing one, is refused where a grant is set or a linked machine
// reports one, so it never reads as the wider grant without it, and is
// ignored where a grant is only shown, so a newer daemon's answer still
// reads.
// Owner: protocol parsing.
#[test]
fn an_unknown_grant_field_is_refused_where_set_and_ignored_where_shown() {
    let newer = json!({"sessions": true, "max_permission_mode": "plan", "no_network": true});
    let shown = LinkGrant::default().up_to(super::PermissionMode::Plan);
    assert_eq!(
        (
            serde_json::from_value::<MeshGrantSetParams>(json!({"machine": "mac", "grant": newer}))
                .is_err(),
            LinkGrant::from_value_strictly(newer.clone()).is_err(),
            serde_json::from_value::<MeshGrantResponse>(json!({ "grant": newer }))
                .map(|response| response.grant)
                .ok(),
        ),
        (true, true, Some(shown))
    );
}
