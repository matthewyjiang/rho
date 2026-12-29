use pretty_assertions::assert_eq;

use super::*;

/// Writes a program at `path`, which no test here runs.
fn place(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

// Covers: an adapter on the PATH wins and is taken as it is, since it may
// find Node.js itself; without one, Rho's own copy runs, from where npm puts
// a program in a prefix on this system, but only for a PATH with the Node.js
// it needs.
// Owner: the adapter lookup.
#[test]
fn an_adapter_on_the_path_wins_over_rhos_own_copy_which_needs_node() {
    let dir = tempfile::tempdir().unwrap();
    let (npm_name, exe) = if cfg!(windows) {
        ("claude-agent-acp.cmd", ".exe")
    } else {
        ("bin/claude-agent-acp", "")
    };
    let own_copy = program_in(&dir.path().join("prefix"));
    assert_eq!(own_copy, dir.path().join("prefix").join(npm_name));
    place(&own_copy);
    let (node, adapter) = (dir.path().join("node"), dir.path().join("adapter"));
    place(&node.join(format!("node{exe}")));
    let on_path = adapter.join(format!("claude-agent-acp{exe}"));
    place(&on_path);
    let absent = dir.path().join("absent");

    for (name, path, own, expected) in [
        ("both", vec![&node, &adapter], &own_copy, Ok(&on_path)),
        ("no node", vec![&adapter], &own_copy, Ok(&on_path)),
        ("own copy", vec![&node], &own_copy, Ok(&own_copy)),
        ("own, no node", vec![], &own_copy, Err(Missing::Node)),
        ("neither", vec![&node], &absent, Err(Missing::Adapter)),
        ("nothing", vec![], &absent, Err(Missing::Adapter)),
    ] {
        let path = std::env::join_paths(path).unwrap();
        let found = resolve_in(Some(&path), Some(own));
        assert_eq!(
            found.as_ref().map(CliExecutable::path).map_err(|why| *why),
            expected.map(PathBuf::as_path),
            "{name}"
        );
    }
}
