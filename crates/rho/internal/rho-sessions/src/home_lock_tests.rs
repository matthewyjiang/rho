use std::fs;

use pretty_assertions::assert_eq;

use super::*;

// Covers: a folder moves under a process that holds its path, never moves
// once that process ended, or replaces what `state/` already has.
// Owner: the Rho home's lock
#[test]
fn a_home_is_tidied_only_while_nobody_shares_it() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let read = |name: &str| fs::read_to_string(home.join(name)).ok();
    let shared = share(home);
    fs::write(home.join("plugins.toml"), "old").unwrap();
    fs::create_dir(home.join("logs")).unwrap();
    fs::create_dir(home.join("state/logs")).unwrap();

    move_into_state(home);
    assert_eq!(read("plugins.toml").as_deref(), Some("old"));

    drop(shared);
    move_into_state(home);
    assert_eq!(read("plugins.toml"), None);
    assert_eq!(read("state/plugins.toml").as_deref(), Some("old"));
    assert!(home.join("logs").exists());
}
