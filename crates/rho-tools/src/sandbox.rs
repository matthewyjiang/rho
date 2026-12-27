//! Runs a command where it can't harm or read the machine: offline, with
//! nothing of the disk but the system's programs and the Git data of the
//! projects it is given, read-only, and with no way to keep what it writes.
//! Linux only.
//!
//! It never sees a project's folder, where ignored files, changes and sockets
//! are. `checkout.sh` makes it a checkout of its own instead, in memory.
//!
//! Three programs hold it, and none of them is weakened when it can't do its
//! part: the command doesn't start then, and the result says why.
//!
//! - `systemd-run` puts all of it in a scope of its own, which limits its
//!   memory and tasks, and ends it should Rho be gone.
//! - A few lines of `sh` in that scope check that the limits hold, start
//!   `bwrap`, and name a limit that was hit. They run outside of the sandbox.
//! - `bwrap` builds the sandbox: namespaces of its own for files, processes,
//!   users and the network, and the system calls [`filter`] refuses.
//!
//! What a command may see is the caller's to decide, and nobody is asked
//! before one runs.

mod filter;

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
use tokio::process::Command;

use crate::{
    bash::ProcessGroupGuard,
    sdk_support::map_app_error,
    shell_process::{self, ShellOutcome},
    tool::ToolError as AppToolError,
    Rendered, RunCancellation,
};

/// What a command may use. The heaviest job tried, which downloaded Node and
/// installed two npm packages, took 4 s, 517 MiB with its files, and 15
/// tasks; a whole clone of rho 6.5 s.
#[derive(Clone, Copy)]
struct Limits {
    time: Duration,
    /// Also for what it writes, which is all in memory.
    memory_mib: u64,
    /// Processes and threads at once.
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

/// How much longer than Rho systemd waits before it ends a command, which it
/// has to only if Rho is gone.
const GRACE: Duration = Duration::from_secs(10);

/// How long the sandbox may take to run nothing. It took 85 ms at the most
/// in 40 runs, so one that takes this long doesn't work.
const LONGEST_CHECK: Duration = Duration::from_secs(10);

/// Runs `command` with `bash` in a sandbox, in its `/tmp`. Those of `folders`
/// that are Git projects are there at their own paths, as they were last
/// committed. It can read all else in their Git data too, but not Git's
/// settings, which can hold passwords. One that can't be checked out is not
/// there, and the output says so. `folders` are absolute and resolved.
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
        "git --version",
        Vec::new(),
        crate::DEFAULT_MAX_OUTPUT_BYTES,
        &RunCancellation::default(),
    )
    .await;
    match checked {
        Ok(run) if !run.is_failure() => None,
        Ok(run) => {
            let said = run.data().map(|outcome| outcome.stderr.trim());
            let why = said.filter(|said| !said.is_empty());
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
    let command = sandboxed(limits, command, &projects)?;
    let output = ProcessOutputLimits::new(max_output_bytes, Some(limits.time));
    shell_process::run_command::<ProcessGroupGuard>(
        command,
        &output,
        cancellation.clone(),
        &mut |_| {},
        /*hand_over*/ None,
    )
    .await
}

fn not_run(why: impl std::fmt::Display) -> AppToolError {
    AppToolError::Message(format!("The command was not run. {why}."))
}

/// A folder of a Git project, and what of its Git data a command gets.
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
    // One in another comes after it, which would take its place otherwise.
    folders.sort();
    folders.dedup();
    folders.retain(|folder| folder.join(".git").symlink_metadata().is_ok());
    let project = |folder: PathBuf| {
        let git = folder.join(".git");
        // A link could lead anywhere, and `bwrap` would follow it.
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

/// `command` as systemd runs it, for `projects`.
fn sandboxed(limits: Limits, command: &str, projects: &[Project]) -> Result<Command, AppToolError> {
    for (program, package) in [
        (SYSTEMD_RUN, "systemd, version 254 or later"),
        (BWRAP, "bubblewrap, version 0.8 or later"),
    ] {
        if !Path::new(program).exists() {
            return Err(not_run(format!(
                "The sandbox needs {program}. Install {package}"
            )));
        }
    }
    let memory = limits.memory_bytes();
    let mut sandboxed = Command::new(SYSTEMD_RUN);
    sandboxed
        .args(["--user", "--scope", "--quiet", "--collect"])
        // Or it is the command, which the journal would keep.
        .arg("--description=A command that Rho runs in a sandbox")
        // Or it puts its own environment in for each `${name}` of the command.
        .arg("--expand-environment=no")
        .arg(format!("--property=MemoryMax={memory}"))
        .arg("--property=MemorySwapMax=0")
        .arg(format!("--property=TasksMax={}", limits.tasks))
        .arg(format!(
            "--property=RuntimeMaxSec={}",
            (limits.time + GRACE).as_secs()
        ))
        .args(["/bin/sh", "-c"])
        .arg(in_scope(limits))
        .args(["sh", BWRAP])
        .args(SYSTEM)
        .args(["--size", &memory.to_string(), "--tmpfs", "/tmp"]);
    for (number, project) in projects.iter().enumerate() {
        for path in &project.data {
            let name = path.file_name().unwrap_or_default();
            let at = Path::new("/git").join(number.to_string()).join(name);
            sandboxed.arg("--ro-bind").arg(path).arg(at);
        }
    }
    sandboxed
        .args(["--chdir", "/tmp", "--", "/usr/bin/bash", "-c"])
        .args([include_str!("sandbox/checkout.sh"), "bash", command])
        .args(projects.iter().map(|project| &project.folder));
    // The first process in the sandbox shows the environment `bwrap` was
    // started with, whatever that sets for the command. So this is all of it.
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    let user = unsafe { libc::geteuid() };
    sandboxed
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("XDG_RUNTIME_DIR", format!("/run/user/{user}"));
    // It fits a pipe many times over, so writing it waits for nobody.
    let (filter, mut writer) = std::io::pipe()?;
    writer.write_all(&filter::program())?;
    drop(writer);
    sandboxed
        .current_dir("/")
        .stdin(Stdio::from(filter))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // What started Rho may have left it open files that every child gets, and
    // `bwrap` would pass them on.
    // SAFETY: only makes a system call, which is allowed between fork and exec.
    unsafe {
        sandboxed.pre_exec(|| {
            let closed = libc::syscall(
                libc::SYS_close_range,
                3,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            );
            if closed == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    Ok(sandboxed)
}

const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";
const BWRAP: &str = "/usr/bin/bwrap";

/// What `bwrap` is told whatever it runs.
#[rustfmt::skip]
const SYSTEM: &[&str] = &[
    "--unshare-user", "--unshare-all", "--disable-userns",
    "--die-with-parent", "--new-session",
    "--hostname", "sandbox",
    // The script below hands the filter over there.
    "--seccomp", "3",
    "--clearenv",
    "--setenv", "PATH", "/usr/bin",
    "--setenv", "HOME", "/tmp",
    "--setenv", "LANG", "C.UTF-8",
    "--ro-bind", "/usr", "/usr",
    "--symlink", "usr/bin", "/bin",
    "--symlink", "usr/sbin", "/sbin",
    "--symlink", "usr/lib", "/lib",
    "--symlink", "usr/lib64", "/lib64",
    // Where Debian's `awk`, `cc` and others lead, and where libraries are.
    "--ro-bind-try", "/etc/alternatives", "/etc/alternatives",
    "--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache",
    "--proc", "/proc",
    "--dev", "/dev",
    "--remount-ro", "/dev",
];

/// What runs its arguments in the scope. systemd takes a limit it can't
/// enforce without a word, so it looks at the control group itself. Once the
/// memory ran out, systemd may send SIGTERM to all of the scope: that ends the
/// sandbox, and this only after it said why. So no other program reads the
/// counts, which the signal would end.
fn in_scope(limits: Limits) -> String {
    let memory = limits.memory_bytes();
    let Limits {
        memory_mib, tasks, ..
    } = limits;
    format!(
        r#"trap : TERM
# Some systems keep what a crashed program had in memory.
ulimit -c 0
group=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
if [ "$(cat "$group/memory.max")" != {memory} ] || [ "$(cat "$group/pids.max")" != {tasks} ]; then
    echo "The command was not run. systemd can't limit its memory and tasks here." >&2
    exit 1
fi
"$@" 3<&0 </dev/null
code=$?
check() {{
    while read -r name count; do
        [ "$name" = "$2" ] && [ "$count" != 0 ] || continue
        echo "Limit reached: $3." >&2
        [ "$code" != 0 ] || code=1
    done <"$group/$1"
}}
check memory.events oom_kill "{memory_mib} MiB of memory, with the files it wrote"
check pids.events max "{tasks} processes and threads at once"
exit $code"#
    )
}

#[cfg(test)]
#[path = "sandbox_tests.rs"]
mod tests;
