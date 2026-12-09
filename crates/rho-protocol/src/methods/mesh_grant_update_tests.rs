use pretty_assertions::assert_eq;
use serde_json::json;

use super::{LinkGrantFolders, MeshGrantUpdateParams};
use crate::methods::{LinkGrant, MeshGrantSetParams, PermissionMode};

// Covers: an update reads as the parts it names, `"any"` or `{"only": [..]}`
// for folders, writes back the same JSON, and a part this crate does not
// know is refused, so a newer client's narrowing part never reads as an
// update without it.
// Owner: protocol parsing.
#[test]
fn an_update_reads_the_parts_it_names_and_refuses_one_it_does_not_know() {
    let cases = [
        (
            json!({"machine": "mac", "max_permission_mode": "plan"}),
            Some(MeshGrantUpdateParams::new("mac").with_max_permission_mode(PermissionMode::Plan)),
        ),
        (
            json!({"machine": "mac", "sessions": false, "folders": "any"}),
            Some(
                MeshGrantUpdateParams::new("mac")
                    .with_sessions(false)
                    .with_folders(LinkGrantFolders::Any),
            ),
        ),
        (
            json!({"machine": "mac", "folders": {"only": ["/src"]}}),
            Some(
                MeshGrantUpdateParams::new("mac")
                    .with_folders(LinkGrantFolders::Only(vec!["/src".into()])),
            ),
        ),
        (json!({"machine": "mac", "no_network": true}), None),
        (
            json!({"machine": "mac", "folders": {"except": ["/src"]}}),
            None,
        ),
    ];
    for (wire, expected) in cases {
        let read = serde_json::from_value::<MeshGrantUpdateParams>(wire.clone()).ok();
        let written = read
            .as_ref()
            .map(|read| serde_json::to_value(read).unwrap());
        assert_eq!(
            (read, written),
            (expected.clone(), expected.map(|_| wire.clone())),
            "{wire}"
        );
    }
}

// Covers: an update changes only the parts it names and leaves the rest of
// the kept grant as it was, and setting a whole grant is the update naming
// every part of it, so `grant/set` and `grant/update` apply alike.
// Owner: protocol grant semantics.
#[test]
fn an_update_changes_only_what_it_names() {
    let kept = LinkGrant::default()
        .up_to(PermissionMode::AllowEdits)
        .in_folders(vec!["/src".into()]);
    let set = LinkGrant::default().up_to(PermissionMode::Plan);
    let cases = [
        (MeshGrantUpdateParams::new("mac"), kept.clone()),
        (
            MeshGrantUpdateParams::new("mac").with_sessions(false),
            kept.clone().without_sessions(),
        ),
        (
            MeshGrantUpdateParams::new("mac").with_max_permission_mode(PermissionMode::Auto),
            kept.clone().up_to(PermissionMode::Auto),
        ),
        (
            MeshGrantUpdateParams::new("mac").with_folders(LinkGrantFolders::Any),
            LinkGrant::default().up_to(PermissionMode::AllowEdits),
        ),
        (
            MeshGrantUpdateParams::from(MeshGrantSetParams::new("mac", set.clone())),
            set,
        ),
    ];
    for (update, expected) in cases {
        assert_eq!(update.applied_to(kept.clone()), expected, "{update:?}");
    }
}
