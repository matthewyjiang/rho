use std::path::Path;

use pretty_assertions::assert_eq;

use super::*;

/// What npm writes for the package's program, but for `node`: a script that
/// runs the one it finds beside itself.
const SHIM: &str = "@ECHO off\r\n\
    SETLOCAL\r\n\
    SET \"dp0=%~dp0\"\r\n\
    \"%dp0%\\node_modules\\adapter.cmd\" %*\r\n";

/// Stands in for the adapter's Node.js script.
const ADAPTER: &str = "@ECHO off\r\n\
    IF \"%~1 %~2\"==\"--cli --version\" EXIT /b 0\r\n\
    ECHO unexpected arguments: %* >&2\r\n\
    EXIT /b 1\r\n";

/// An npm that installs what is in the `package` folder beside it, and takes
/// no verbatim path as its prefix.
const NPM_SCRIPT: &str = "@ECHO off\r\n\
    IF NOT \"%~1 %~2 %~3\"==\"install -g --prefix\" EXIT /b 1\r\n\
    SET \"prefix=%~4\"\r\n\
    IF \"%prefix:~0,4%\"==\"\\\\?\\\" EXIT /b 1\r\n\
    MKDIR \"%~4\\node_modules\" || EXIT /b 1\r\n\
    COPY /y \"%~dp0package\\claude-agent-acp.cmd\" \"%~4\\claude-agent-acp.cmd\" || EXIT /b 1\r\n\
    COPY /y \"%~dp0package\\node_modules\\adapter.cmd\" \"%~4\\node_modules\\adapter.cmd\" || EXIT /b 1\r\n\
    EXIT /b 0\r\n";

fn write_package(prefix: &Path) {
    std::fs::create_dir_all(prefix.join("node_modules")).unwrap();
    std::fs::write(prefix.join("claude-agent-acp.cmd"), SHIM).unwrap();
    std::fs::write(prefix.join("node_modules").join("adapter.cmd"), ADAPTER).unwrap();
}

/// Installs in `rho_home` as the daemon does, with `path` as the login's
/// `PATH`, answering all a failure says.
async fn install_with(rho_home: &Path, path: &Path) -> Result<(), String> {
    let system = std::env::var("SystemRoot").unwrap();
    let environment = Ambient::client(&[
        ("PATH", path.to_str().unwrap()),
        ("SystemRoot", system.as_str()),
    ]);
    install(rho_home, &environment, &CancellationToken::new())
        .await
        .map_err(|error| format!("{error}\n{}", error.output().unwrap_or_default()))
}

// Covers: `cmd.exe` runs the adapter's `.cmd` in a rho home spelled as the
// daemon spells its own, `\\?\C:\...`, both to keep a copy that runs and to
// check a new one, which is then moved into place.
// Owner: the adapter's install, on Windows.
#[tokio::test]
async fn an_adapter_runs_in_a_rho_home_with_a_verbatim_path() {
    let dir = tempfile::tempdir().unwrap();
    let home = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::canonicalize(path).unwrap()
    };
    let without_npm = dir.path().join("empty");
    std::fs::create_dir(&without_npm).unwrap();
    let with_npm = dir.path().join("bin");
    write_package(&with_npm.join("package"));
    std::fs::write(with_npm.join("npm.cmd"), NPM_SCRIPT).unwrap();

    let has_copy = home("has-copy");
    write_package(&crate::paths::claude_adapter_dir(&has_copy));
    let new = home("new");

    // No npm, so a copy that is not kept cannot be replaced.
    let kept = install_with(&has_copy, &without_npm).await;
    let installed = install_with(&new, &with_npm).await;

    assert_eq!((kept, installed), (Ok(()), Ok(())));
    assert!(program_in(&crate::paths::claude_adapter_dir(&new)).is_file());
}
