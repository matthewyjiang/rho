use super::*;
use pretty_assertions::assert_eq;
use std::path::Path;

// Covers: a shim cannot pick its interpreter up from a relative entry
// or an alias of the daemon's working directory on a refreshed PATH.
// Owner: host search path filtering.
#[test]
fn only_absolute_directories_outside_the_working_directory_survive() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = env::current_dir().unwrap();
    let path =
        env::join_paths([Path::new(""), Path::new("bin"), &cwd.join("."), dir.path()]).unwrap();
    assert_eq!(
        absolute_directories(path),
        Some(dir.path().as_os_str().to_owned())
    );
}
