use std::{ffi::OsString, path::Path};

use pretty_assertions::assert_eq;

use super::{resolve, server_args};
use crate::{antigravity_runtime::agent_file::RunAgent, session_environment::Ambient};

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

// Covers: agy 1.5.0 finds no agent under a verbatim root, so a run whose
// directory is canonical would be refused on every start.
// Owner: unit (the paths of agy's argv)
#[test]
fn agy_gets_the_run_directory_as_plain_paths() {
    let agent = RunAgent {
        root: r"\\?\C:\rho home\run\agy".into(),
        name: "rho-run-1".into(),
    };

    assert_eq!(
        server_args(&agent, Path::new(r"\\?\C:\rho home\run\agy-server.log")),
        [
            "acp",
            "--cli_dir_name",
            "rho",
            "--log-file",
            r"C:\rho home\run\agy-server.log",
            "--add-dir",
            r"C:\rho home\run\agy",
            "--agent",
            "rho-run-1",
        ]
        .map(OsString::from)
    );
}
