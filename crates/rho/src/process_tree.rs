//! Per-platform supervision of a child and everything it starts.
//!
//! Unix gets a new session (and so a process group) without a controlling
//! terminal, Windows a kill-on-close job. Windows starts the
//! child suspended, assigns it to the job, and only then resumes its primary
//! thread. Dropping the owner terminates descendants, including on cancellation.

use std::{
    io,
    pin::pin,
    process::{ExitStatus, Output, Stdio},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _},
    process::Command,
};

mod soft_end;

pub(crate) use soft_end::{output_until, LeftRunning};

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

/// [`supervised_output`] of a command that may print much: `take` gets its
/// standard output as it comes, and the answer holds none of it.
pub(crate) async fn supervised_feed(
    command: &mut Command,
    mut take: impl FnMut(&[u8]),
) -> io::Result<Output> {
    SupervisedTree::prepare(command);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _tree = SupervisedTree::attach(&child)?;
    let stdout = child.stdout.take();
    let feed = async move {
        if let Some(mut stdout) = stdout {
            let mut read = Vec::with_capacity(FEED_BYTES);
            while stdout.read_buf(&mut read).await? > 0 {
                take(&read);
                read.clear();
            }
        }
        Ok(())
    };
    let ((), output) = tokio::try_join!(feed, child.wait_with_output())?;
    Ok(output)
}

/// How much [`supervised_feed`] reads at once: what a pipe holds on Linux.
const FEED_BYTES: usize = 64 << 10;

/// How long after a command ended [`supervised_output_capped`] still reads.
/// What it printed is in the pipe by then and takes milliseconds to read;
/// only a process that left its tree keeps the pipe open longer.
const DRAIN_DEADLINE: Duration = Duration::from_secs(1);

/// How much of what a command prints [`supervised_output_capped`] reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OutputCaps {
    /// The most bytes of standard output; one more ends the command.
    pub(crate) stdout: usize,
    /// How much of the end of its error output is kept, in bytes. The rest
    /// is read and dropped.
    pub(crate) stderr_tail: usize,
}

/// Why [`supervised_output_capped`] has no output.
#[derive(Debug)]
pub(crate) enum CappedError {
    Io(io::Error),
    /// It printed more than [`OutputCaps::stdout`], and was killed.
    TooLong,
}

/// [`supervised_output_with_input`] for a program that may print anything:
/// it reads no more than `caps` allows. Everything the command started is
/// killed as soon as the command itself ends, so one it left behind holding
/// its output open keeps no caller waiting; one that left the tree, as a
/// daemon does, holds it up for [`DRAIN_DEADLINE`].
pub(crate) async fn supervised_output_capped(
    command: &mut Command,
    input: Vec<u8>,
    caps: OutputCaps,
) -> Result<Output, CappedError> {
    supervised_output_streamed(command, input, caps, |_| ()).await
}

/// [`supervised_output_capped`] that also hands `on_printed` each piece of
/// standard output as it is read, for a program that waits for someone who
/// has to see what it printed.
pub(crate) async fn supervised_output_streamed(
    command: &mut Command,
    input: Vec<u8>,
    caps: OutputCaps,
    on_printed: impl FnMut(&[u8]),
) -> Result<Output, CappedError> {
    SupervisedTree::prepare(command);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(CappedError::Io)?;
    let mut tree = SupervisedTree::attach(&child).map_err(CappedError::Io)?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (mut printed, mut tail) = (Vec::new(), Vec::new());
    let status = {
        let write = async {
            if let Some(mut stdin) = stdin {
                // A child that exits without reading all of it says why itself.
                let _ = stdin.write_all(&input).await;
            }
            Ok(())
        };
        let mut pipes = pin!(async {
            tokio::try_join!(
                write,
                read_whole(stdout, caps.stdout, &mut printed, on_printed),
                read_tail(stderr, caps.stderr_tail, &mut tail),
            )
        });
        let mut ended = pin!(async {
            let status = child.wait().await.map_err(CappedError::Io);
            tree.kill();
            status
        });
        tokio::select! {
            status = &mut ended => {
                let status = status?;
                if let Ok(read) = tokio::time::timeout(DRAIN_DEADLINE, pipes).await {
                    read?;
                }
                status
            }
            read = &mut pipes => {
                read?;
                ended.await?
            }
        }
    };
    Ok(Output {
        status,
        stdout: printed,
        stderr: tail,
    })
}

/// Reads all `pipe` gives into `read`, unless it is over `most` bytes, and
/// hands each piece to `on_read`.
async fn read_whole(
    pipe: Option<impl AsyncRead + Unpin>,
    most: usize,
    read: &mut Vec<u8>,
    mut on_read: impl FnMut(&[u8]),
) -> Result<(), CappedError> {
    if let Some(pipe) = pipe {
        let one_more = u64::try_from(most).unwrap_or(u64::MAX).saturating_add(1);
        let mut pipe = pipe.take(one_more);
        let mut before = 0;
        while pipe.read_buf(read).await.map_err(CappedError::Io)? > 0 {
            on_read(&read[before..]);
            before = read.len();
        }
    }
    if read.len() > most {
        return Err(CappedError::TooLong);
    }
    Ok(())
}

/// Reads all `pipe` gives, keeping the last `most` bytes in `tail`.
async fn read_tail(
    pipe: Option<impl AsyncRead + Unpin>,
    most: usize,
    tail: &mut Vec<u8>,
) -> Result<(), CappedError> {
    if let Some(mut pipe) = pipe {
        while pipe.read_buf(tail).await.map_err(CappedError::Io)? > 0 {
            tail.drain(..tail.len().saturating_sub(most));
        }
    }
    Ok(())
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

/// Kills the process group `leader` leads, with all it started in it: for
/// a child started in a group or session of its own, by the id it had
/// (`Child::id`, `None` once reaped), as the login shell and a clone stop.
#[cfg(unix)]
pub(crate) fn kill_group(leader: Option<u32>) {
    signal_group(leader, libc::SIGKILL);
}

/// Sends `signal` to the process group `leader` leads, as [`kill_group`]
/// does; signal 0 sends none. Answers whether the group had a member.
#[cfg(unix)]
pub(crate) fn signal_group(leader: Option<u32>, signal: libc::c_int) -> bool {
    let Some(group) = leader.and_then(|id| libc::pid_t::try_from(id).ok()) else {
        return false;
    };
    // SAFETY: killpg takes no pointers. The group is the child's: no
    // process takes its id while the group has members, and once it has
    // none, killpg finds nothing to signal.
    unsafe { libc::killpg(group, signal) == 0 }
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

#[cfg(all(test, unix))]
#[path = "process_tree_tests.rs"]
mod tests;
