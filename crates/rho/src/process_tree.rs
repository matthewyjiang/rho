//! Per-platform supervision of a child and everything it starts.
//!
//! Unix gets a new session (and so a process group) without a controlling
//! terminal, Windows a kill-on-close job. Windows starts the
//! child suspended, assigns it to the job, and only then resumes its primary
//! thread. Dropping the owner terminates descendants, including on cancellation.

use std::{
    io,
    process::{ExitStatus, Output, Stdio},
};

use tokio::{io::AsyncWriteExt as _, process::Command};

/// Terminates a supervised process tree.
///
/// `kill` must be idempotent and safe to call repeatedly: the run loop calls it
/// on every exit path and `Drop` calls it again.
pub(crate) trait ProcessTree: Sized + Send {
    /// Configures the command before spawn.
    fn prepare(command: &mut Command);

    fn attach(child: &tokio::process::Child) -> std::io::Result<Self>;

    fn kill(&mut self);
}

#[cfg(unix)]
pub(crate) struct SupervisedTree {
    pid: Option<u32>,
}

#[cfg(unix)]
impl ProcessTree for SupervisedTree {
    fn prepare(command: &mut Command) {
        rho_tools::process_session::start_new_session(command.as_std_mut());
    }

    fn attach(child: &tokio::process::Child) -> std::io::Result<Self> {
        Ok(Self { pid: child.id() })
    }

    fn kill(&mut self) {
        let Some(pid) = self.pid.take().and_then(|pid| i32::try_from(pid).ok()) else {
            return;
        };
        // A negative PID targets the group created by `start_new_session`, so
        // descendants die with the child rather than surviving it.
        let _ = unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
}

#[cfg(windows)]
pub(crate) struct SupervisedTree(rho_tools::process_supervision::WindowsJob);

#[cfg(windows)]
impl ProcessTree for SupervisedTree {
    fn prepare(command: &mut Command) {
        rho_tools::process_supervision::WindowsJob::prepare(command);
    }

    fn attach(child: &tokio::process::Child) -> std::io::Result<Self> {
        rho_tools::process_supervision::WindowsJob::attach(child).map(Self)
    }

    fn kill(&mut self) {
        self.0.kill();
    }
}

impl Drop for SupervisedTree {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Runs `command` to its end with its output piped, in a [`SupervisedTree`]
/// of its own: on Unix a session with no terminal, so nothing in it can
/// prompt on one, and everything in it is killed once it ends or the caller
/// stops waiting, as at a deadline.
pub(crate) async fn supervised_output(command: &mut Command) -> io::Result<Output> {
    run_supervised(command, None).await
}

/// [`supervised_output`] with `input` written to the command's standard
/// input, which then closes, while its output is read, so neither waits on
/// a full pipe.
pub(crate) async fn supervised_output_with_input(
    command: &mut Command,
    input: Vec<u8>,
) -> io::Result<Output> {
    run_supervised(command, Some(input)).await
}

/// How `command` ended, run as [`supervised_output`] runs one but with what
/// it prints discarded unread, as when that is a secret.
pub(crate) async fn supervised_status(command: &mut Command) -> io::Result<ExitStatus> {
    SupervisedTree::prepare(command);
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let _tree = SupervisedTree::attach(&child)?;
    child.wait().await
}

async fn run_supervised(command: &mut Command, input: Option<Vec<u8>>) -> io::Result<Output> {
    SupervisedTree::prepare(command);
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _tree = SupervisedTree::attach(&child)?;
    let stdin = child.stdin.take();
    let write = async move {
        if let (Some(input), Some(mut stdin)) = (input, stdin) {
            // A child that exits without reading all of it says why itself.
            let _ = stdin.write_all(&input).await;
        }
    };
    let ((), output) = tokio::join!(write, child.wait_with_output());
    output
}

/// Test probe for whether a killed tree's member is still running.
#[cfg(all(test, unix))]
pub(crate) fn process_is_running(pid: i32) -> bool {
    if unsafe { libc::kill(pid, 0) } == -1 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        // A container's PID 1 may not reap orphaned grandchildren. Zombies are
        // terminated even though kill(pid, 0) continues to find their PID.
        let Some((_, fields)) = stat.rsplit_once(") ") else {
            return true;
        };
        !fields.starts_with("Z ")
    }
    #[cfg(not(target_os = "linux"))]
    true
}
