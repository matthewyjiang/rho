//! Runs a helper after the extension host has checked its bare name.

use std::{path::Path, process::Stdio};

use anyhow::{ensure, Context, Result};
use rho_host_process::supervised_command::{ProcessTree, SupervisedTree};
use rho_sdk::ProcessEnvironment;
use rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt as _},
    process::Command,
};

/// Dropping the future stops the helper and everything it started.
pub(super) async fn run(
    argv: Vec<String>,
    stdin: Option<String>,
    cwd: &Path,
    environment: &ProcessEnvironment,
) -> Result<(i32, String)> {
    let (program, args) = argv.split_first().context("missing helper name")?;
    let path = rho_tools::process_variable(environment, "PATH")
        .filter(|path| !path.is_empty())
        .with_context(|| format!("could not find helper `{program}`: PATH is unset or empty"))?;
    // Helpers start before approval. Filter the child's PATH as well: an
    // `env` shebang or a shim can do a second executable lookup.
    let cwd = cwd.canonicalize()?;
    // A session at home or above it (including /) still needs the user's
    // own install directories, such as ~/.local/bin and ~/.cargo/bin.
    let above_home = rho_other_agents::paths::home_dir_from_env(|key| {
        rho_tools::process_variable(environment, key)
    })
    .and_then(|home| home.canonicalize().ok())
    .is_some_and(|home| home.starts_with(&cwd));
    let directories = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| dir.canonicalize().ok())
        .filter(|dir| dir != &cwd && (above_home || !dir.starts_with(&cwd)));
    let path = std::env::join_paths(directories)?;
    ensure!(
        !path.is_empty(),
        "could not find helper `{program}`: no absolute directory in PATH outside the command directory; add one to run helpers"
    );
    // Never retry with a bare name: that can search the daemon's PATH on Windows.
    #[cfg(unix)]
    let executable =
        rho_tools::process_session::program_on_path(program.as_ref(), Some(&path), &cwd);
    #[cfg(windows)]
    let executable = {
        // Only native executables. PATHEXT lookup can select a batch file,
        // which Command would implicitly run through cmd.exe.
        let name = if program.to_ascii_lowercase().ends_with(".exe") {
            program.to_owned()
        } else {
            format!("{program}.exe")
        };
        std::env::split_paths(&path)
            .map(|dir| dir.join(&name))
            .find(|candidate| candidate.is_absolute() && candidate.is_file())
    };
    let mut command =
        Command::new(executable.filter(|path| path.is_file()).with_context(|| {
            format!(
                "could not find helper `{program}`; searched {}",
                path.to_string_lossy()
            )
        })?);
    rho_tools::apply_process_environment(&mut command, environment).map_err(anyhow::Error::msg)?;
    command
        .env("PATH", path)
        .args(args)
        .current_dir(cwd)
        .stdin(stdin.as_ref().map_or_else(Stdio::null, |_| Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    SupervisedTree::prepare(&mut command);
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        // creation_flags replaces rather than extends the job's flags.
        command.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("could not start helper `{program}`"))?;
    let mut tree = SupervisedTree::attach(&child)?;
    let stdout = child.stdout.take().context("missing helper stdout")?;
    // Dropping this future kills the tree on cancellation, timeout or overflow.
    // Also end descendants holding the pipe as soon as the helper itself exits.
    let pipe = child.stdin.take().zip(stdin);
    let write = async {
        if let Some((mut pipe, text)) = pipe {
            // A helper may end without reading all of it.
            let _ = pipe.write_all(text.as_bytes()).await;
        }
        Ok(())
    };
    let wait = async {
        let status = child.wait().await?;
        tree.kill();
        status
            .code()
            .context("helper terminated without an exit code")
    };
    let read = async {
        let mut bytes = Vec::new();
        let probe = DEFAULT_MAX_OUTPUT_BYTES as u64 + 1;
        stdout.take(probe).read_to_end(&mut bytes).await?;
        ensure!(
            bytes.len() <= DEFAULT_MAX_OUTPUT_BYTES,
            "helper `{program}` stdout exceeds {DEFAULT_MAX_OUTPUT_BYTES} bytes (at least {probe} bytes)"
        );
        String::from_utf8(bytes).context("helper stdout is not UTF-8")
    };
    let (code, out, ()) = tokio::try_join!(wait, read, write)?;
    Ok((code, out))
}

#[cfg(all(test, unix))]
#[path = "run_tests.rs"]
mod tests;
