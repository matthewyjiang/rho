use pretty_assertions::assert_eq;
use rho_protocol::{LinkGrantFolders, MeshGrantUpdateParams, PermissionMode};

use super::checked;

// Covers: a change to a grant is applied only with a mode this rho knows
// and folders that are directories here, each kept canonical in its plain
// form (no Windows verbatim prefix), as the daemon records workspaces;
// anything else is refused, never kept as a grant the machine could not
// enforce. A part the change does not name is left unchecked.
// Owner: app::mesh::grants.
#[test]
fn a_grant_change_is_applied_with_known_modes_and_real_folders() {
    let home = tempfile::TempDir::new().unwrap();
    let folder = home.path().join("src");
    std::fs::create_dir(&folder).unwrap();
    let file = home.path().join("notes.txt");
    std::fs::write(&file, "").unwrap();
    let canonical = crate::paths::canonicalize(&folder).unwrap();
    let through_parent = folder.join("..").join("src");

    let update = || MeshGrantUpdateParams::new("mac");
    let only = |folders| update().with_folders(LinkGrantFolders::Only(folders));
    let kept = |update: MeshGrantUpdateParams| checked(update).map_err(drop);
    let cases = [
        (update(), Ok(update())),
        (
            update().with_folders(LinkGrantFolders::Any),
            Ok(update().with_folders(LinkGrantFolders::Any)),
        ),
        (
            only(vec![through_parent]).with_max_permission_mode(PermissionMode::AllowEdits),
            Ok(only(vec![canonical]).with_max_permission_mode(PermissionMode::AllowEdits)),
        ),
        (
            update().with_max_permission_mode(PermissionMode::Unknown),
            Err(()),
        ),
        (only(Vec::new()), Err(())),
        (only(vec!["src".into()]), Err(())),
        (only(vec![home.path().join("missing")]), Err(())),
        (only(vec![file]), Err(())),
    ];
    for (update, expected) in cases {
        assert_eq!(kept(update.clone()), expected, "{update:?}");
    }
}
