use pretty_assertions::assert_eq;

use super::resolve;
use crate::session_environment::Ambient;

// Covers: a daemon finds agy on the PATH a Windows client sent, which
// Windows names `Path`, as a child started with it would.
// Owner: unit (client variables, through agy's lookup)
#[test]
fn agy_is_found_on_the_path_a_windows_client_names_path() {
    let bin = tempfile::tempdir().unwrap();
    let agy = bin.path().join("agy.exe");
    std::fs::write(&agy, "").unwrap();
    let ambient = Ambient::client(&[("Path", bin.path().to_str().unwrap())]);

    assert_eq!(
        resolve(&ambient).map(|found| found.path().to_owned()),
        Ok(agy)
    );
}
