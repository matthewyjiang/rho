use pretty_assertions::assert_eq;
use rho_protocol::{LinkGrant, PermissionMode};

use super::checked;

// Covers: a grant is kept only with a mode this rho knows and folders
// that are directories here, each kept canonical in its plain form (no
// Windows verbatim prefix), as the daemon records workspaces; anything else is
// refused, never kept as a grant the machine could not enforce.
// Owner: app::mesh::grants.
#[test]
fn a_grant_is_kept_with_known_modes_and_real_folders() {
    let home = tempfile::TempDir::new().unwrap();
    let folder = home.path().join("src");
    std::fs::create_dir(&folder).unwrap();
    let file = home.path().join("notes.txt");
    std::fs::write(&file, "").unwrap();
    let canonical = crate::paths::canonicalize(&folder).unwrap();
    let through_parent = folder.join("..").join("src");

    let kept = |grant: LinkGrant| checked(grant).map_err(drop);
    let cases = [
        (LinkGrant::default(), Ok(LinkGrant::default())),
        (
            LinkGrant::default()
                .up_to(PermissionMode::AllowEdits)
                .in_folders(vec![through_parent]),
            Ok(LinkGrant::default()
                .up_to(PermissionMode::AllowEdits)
                .in_folders(vec![canonical])),
        ),
        (LinkGrant::default().up_to(PermissionMode::Unknown), Err(())),
        (LinkGrant::default().in_folders(Vec::new()), Err(())),
        (LinkGrant::default().in_folders(vec!["src".into()]), Err(())),
        (
            LinkGrant::default().in_folders(vec![home.path().join("missing")]),
            Err(()),
        ),
        (LinkGrant::default().in_folders(vec![file]), Err(())),
    ];
    for (grant, expected) in cases {
        assert_eq!(kept(grant.clone()), expected, "{grant:?}");
    }
}
