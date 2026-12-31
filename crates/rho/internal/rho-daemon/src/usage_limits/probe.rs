//! Machine-only execution policy for the fixed `/limits` CLI reads. Neither
//! executable lookup nor child setup takes a session or client environment.

use std::{env, ffi::OsString, path::PathBuf, time::Duration};

use rho_other_agents::cli_runtime::{
    run_bounded_command_with_timeout, BoundedOutput, CliExecutable,
};

/// Filter the child's search path too: npm shims and `env` shebangs may
/// themselves look up an interpreter. Never join an empty list as PATH="".
fn machine_path() -> Option<OsString> {
    let path = env::var_os("PATH")?;
    let cwd = env::current_dir().ok()?.canonicalize().ok()?;
    let directories = env::split_paths(&path).filter(|dir| {
        dir.is_absolute() && dir.canonicalize().is_ok_and(|resolved| resolved != cwd)
    });
    env::join_paths(directories).ok().filter(|p| !p.is_empty())
}

pub(crate) fn installed(program: &'static str) -> Option<CliExecutable> {
    CliExecutable::resolve_in(program, Some(&lookup_path()?))
}

/// The `PATH` [`run`] gives a program, to look the program up on; none in a
/// test, which must not run the machine's own.
pub(crate) fn lookup_path() -> Option<OsString> {
    if cfg!(test) {
        return None;
    }
    machine_path()
}

/// Only provider-owned constant arguments. Discard all spawn diagnostics at
/// this boundary; even an invocation error can include a private path.
pub(crate) async fn run(
    executable: &CliExecutable,
    args: &'static [&'static str],
    budget: Duration,
) -> Option<BoundedOutput> {
    let plan = executable.plan(args).ok()?;
    let program = plan.program;
    // The PowerShell shim plan names its interpreter by basename. Never
    // leave resolution to the parent process's implicit search order.
    #[cfg(windows)]
    let program = if program == std::path::Path::new("powershell.exe") {
        system_root()?.join("System32/WindowsPowerShell/v1.0/powershell.exe")
    } else {
        program
    };
    if !program.is_absolute() {
        return None;
    }
    let path = tokio::task::spawn_blocking(machine_path).await.ok()??;
    let mut command = tokio::process::Command::new(program);
    command.args(plan.args).env_clear().env("PATH", path);
    #[cfg(not(windows))]
    {
        let home = PathBuf::from(env::var_os("HOME")?);
        if !home.is_absolute() {
            return None;
        }
        command.current_dir("/").env("HOME", home);
    }
    #[cfg(windows)]
    {
        let root = system_root()?;
        command
            .current_dir(root.join("System32"))
            .env("SystemRoot", root);
        for key in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
            let value = PathBuf::from(env::var_os(key)?);
            if !value.is_absolute() {
                return None;
            }
            command.env(key, value);
        }
    }
    run_bounded_command_with_timeout(command, "limits probe".into(), budget)
        .await
        .ok()
}

#[cfg(windows)]
fn system_root() -> Option<PathBuf> {
    let root = PathBuf::from(env::var_os("SystemRoot")?);
    root.is_absolute().then_some(root)
}
