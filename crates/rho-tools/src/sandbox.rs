//! Runs a command where it can't harm or read the machine: offline, with
//! nothing of the disk but the system's programs and settings and the Git data
//! of the projects it is given, read-only, and with no way to keep what it
//! writes. On Linux, macOS and Windows.
//!
//! It never sees a project's folder, where ignored files, changes and sockets
//! are. `checkout.sh` makes it a checkout of its own instead, or on Windows
//! `checkout.ps1`.
//!
//! Rho starts itself again as [`helper`], which has Microsoft's MXC build the
//! sandbox, with `bwrap`, Seatbelt or a process container, and holds the limits
//! MXC has none for. It ends all the command started once Rho cancels it or is
//! gone. Where any of it can't do its part, the command doesn't start, and the
//! result says why.
//!
//! What a command may see is the caller's to decide, and nobody is asked
//! before one runs.

mod helper;
#[cfg_attr(target_os = "linux", path = "sandbox/limits_linux.rs")]
#[cfg_attr(target_os = "macos", path = "sandbox/limits_macos.rs")]
#[cfg_attr(windows, path = "sandbox/limits_windows.rs")]
mod limits;
#[cfg(windows)]
mod windows;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rho_sdk::{
    tool::{OperationKind, ToolError, ToolMetadata, ToolOutput},
    ProcessOutputLimits,
};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

pub use self::helper::helper;
#[cfg(windows)]
use self::limits::Guard;
#[cfg(unix)]
use crate::bash::ProcessGroupGuard as Guard;
use crate::{
    sdk_support::map_app_error,
    shell_process::{self, ShellOutcome},
    tool::ToolError as AppToolError,
    Rendered, RunCancellation,
};

/// What a command may use. The heaviest job tried, which downloaded Node and
/// installed two npm packages, took 4 s, 517 MiB with its files, and 15
/// tasks; a whole clone of rho 6.5 s.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Limits {
    time: Duration,
    /// On Linux what it writes counts too. Elsewhere that is on the disk, and on
    /// macOS each file can be as large.
    memory_mib: u64,
    /// Processes at once, on Linux with their threads.
    tasks: u32,
}

impl Limits {
    fn memory_bytes(self) -> u64 {
        self.memory_mib << 20
    }
}

const LIMITS: Limits = Limits {
    time: Duration::from_secs(120),
    memory_mib: 4096,
    tasks: 512,
};

/// The argument by which Rho's own program knows that it is to be the [`helper`].
#[cfg(not(test))]
pub const HELPER: &str = "__sandbox";
/// The tests' program runs the test of this name.
#[cfg(test)]
pub const HELPER: &str = "sandbox::tests::is_the_helper";

/// How long the sandbox may take to run nothing. It took 115 ms at the
/// most in 80 runs, so one that takes this long doesn't work.
const LONGEST_CHECK: Duration = Duration::from_secs(10);

/// Runs `command` with `bash`, or PowerShell on Windows, in a sandbox, in an
/// empty folder. Those of `folders` that are Git projects are in it by their
/// names, as they were last committed. It can read all else in their Git data
/// too, but not Git's settings, which can hold passwords. One that can't be
/// checked out is not there, and the output says so. `folders` are absolute and
/// resolved.
///
/// The program that calls this has to run [`helper`] when its first argument
/// is [`HELPER`].
///
/// # Errors
///
/// When it was cancelled, took too long, or could not be started. Anything
/// else that goes wrong is in the output, which says that it failed.
pub async fn run(
    command: &str,
    folders: Vec<PathBuf>,
    max_output_bytes: usize,
    cancellation: &RunCancellation,
) -> Result<ToolOutput, ToolError> {
    run_within(LIMITS, command, folders, max_output_bytes, cancellation)
        .await
        .map_err(map_app_error)?
        .limit_data(max_output_bytes)?
        .into_tool_output(
            ToolMetadata::new()
                .operation(OperationKind::Execute)
                .command_line(command),
        )
}

/// Why this machine can't run commands in the sandbox, if it can't.
pub async fn unavailable() -> Option<String> {
    let limits = Limits {
        time: LONGEST_CHECK,
        ..LIMITS
    };
    let checked = run_within(
        limits,
        // Which the sandbox needs for its checkouts.
        // On some versions of Windows the shell starts there without its commands.
        if cfg!(windows) {
            "$ErrorActionPreference = 'Stop'; [void](Get-ChildItem); git --version"
        } else {
            "git --version"
        },
        Vec::new(),
        crate::DEFAULT_MAX_OUTPUT_BYTES,
        &RunCancellation::default(),
    )
    .await;
    match checked {
        Ok(run) if !run.is_failure() => None,
        Ok(run) => {
            // The last line is the helper's. `bwrap` may have said more before.
            let why = run.data().and_then(|ran| ran.stderr.trim().lines().last());
            Some(why.unwrap_or(run.text().trim()).to_owned())
        }
        Err(error) => Some(error.to_string()),
    }
}

async fn run_within(
    limits: Limits,
    command: &str,
    folders: Vec<PathBuf>,
    max_output_bytes: usize,
    cancellation: &RunCancellation,
) -> Result<Rendered<ShellOutcome>, AppToolError> {
    let projects = tokio::task::spawn_blocking(move || projects(folders))
        .await
        .map_err(not_run)?;
    let request = Request {
        command: command.to_owned(),
        projects,
        limits,
        #[cfg(windows)]
        scratch: scratch().ok_or_else(|| not_run("Your home folder isn't known"))?,
    };
    let (helper, rho_is_there) = start(&request)?;
    let output = ProcessOutputLimits::new(max_output_bytes, Some(limits.time));
    let ran = shell_process::run_command::<Guard>(
        helper,
        &output,
        cancellation.clone(),
        &mut |_| {},
        /*hand_over*/ None,
    )
    .await;
    drop(rho_is_there);
    // The helper does it, unless this just ended that.
    #[cfg(windows)]
    let _ = tokio::task::spawn_blocking(move || limits::delete(&request.scratch)).await;
    ran
}

/// A new folder for a command. Not in the one for temporary files: there Git
/// can't write in the sandbox (microsoft/mxc#1676).
#[cfg(windows)]
fn scratch() -> Option<PathBuf> {
    let set = std::env::var_os("RHO_HOME").filter(|set| !set.is_empty());
    let rho = set.map(PathBuf::from);
    let rho = rho.or_else(|| Some(crate::paths::home_dir()?.join(".rho")))?;
    let name = uuid::Uuid::new_v4().to_string();
    Some(std::path::absolute(rho).ok()?.join("sandbox").join(name))
}

/// The helper for `request`, ready to start. It ends the command once what
/// comes with it is dropped, as it is when Rho ends.
fn start(request: &Request) -> Result<(Command, impl Sized), AppToolError> {
    let mut line = serde_json::to_vec(request).map_err(not_run)?;
    line.push(b'\n');
    let (input, mut rho) = std::io::pipe()?;
    let mut helper = command(request.limits)?;
    helper
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // On a thread, as it may not fit the pipe. The pipe's end is what that
    // returns, so it closes with the thread's handle.
    let rho = std::thread::spawn(move || rho.write_all(&line).map(|()| rho));
    Ok((helper, rho))
}

#[cfg(windows)]
fn command(_limits: Limits) -> std::io::Result<Command> {
    let mut helper = Command::new(std::env::current_exe()?);
    helper.arg(HELPER);
    Ok(helper)
}

#[cfg(unix)]
fn command(limits: Limits) -> std::io::Result<Command> {
    // Rho's own program, also once an upgrade replaced its file.
    let program = if cfg!(target_os = "linux") {
        format!("/proc/{}/exe", std::process::id()).into()
    } else {
        std::env::current_exe()?
    };
    let mut helper = limits::shell(limits)?;
    // Rho kills only the shell, and the helper then ends the command, which
    // could go on without it. systemd may send SIGTERM to both once the memory
    // ran out, which they have to say yet.
    let script = r#"trap "" TERM; { "$0" "$1" <&3 3<&- & } 3<&0; wait $!"#;
    let at_end = limits::at_end(limits);
    helper.arg("-c").arg(format!("{script}\n{at_end}"));
    helper.arg(program).arg(HELPER);
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    let user = unsafe { libc::geteuid() };
    helper
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", std::env::temp_dir())
        .env("XDG_RUNTIME_DIR", format!("/run/user/{user}"))
        .current_dir("/");
    Ok(helper)
}

fn not_run(why: impl std::fmt::Display) -> AppToolError {
    AppToolError::Message(format!("The command was not run. {why}."))
}

/// What [`helper`] reads, as one line of JSON.
#[derive(Serialize, Deserialize)]
struct Request {
    command: String,
    projects: Vec<Project>,
    limits: Limits,
    /// The command's folder. Rho picks it, to delete it if it ends the helper.
    #[cfg(windows)]
    scratch: PathBuf,
}

/// A Git project, and what of its Git data a command gets.
#[derive(Serialize, Deserialize)]
struct Project {
    folder: PathBuf,
    data: Vec<PathBuf>,
}

/// What a project's history and checkout need. Not its settings, which Git does
/// without, nor its logs and hooks: any of them can hold an address with a
/// password.
const DATA: [&str; 5] = ["HEAD", "objects", "packed-refs", "refs", "shallow"];

/// Those of `folders` that are Git projects.
fn projects(mut folders: Vec<PathBuf>) -> Vec<Project> {
    folders.sort();
    folders.dedup();
    folders.retain(|folder| folder.join(".git").symlink_metadata().is_ok());
    let project = |folder: PathBuf| {
        let git = folder.join(".git");
        // A link could lead anywhere, and the sandbox would follow it.
        let is_real = |path: &Path| {
            path.symlink_metadata()
                .is_ok_and(|found| !found.is_symlink())
        };
        let data = DATA.map(|name| git.join(name)).into_iter();
        let data = data.filter(|path| is_real(&git) && is_real(path)).collect();
        Project { folder, data }
    };
    folders.into_iter().map(project).collect()
}

#[cfg(all(test, unix))]
#[path = "sandbox_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "sandbox_windows_tests.rs"]
mod tests;
