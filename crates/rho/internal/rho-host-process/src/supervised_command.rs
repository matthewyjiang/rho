//! Per-platform supervision of a child and everything it starts.
//!
//! Unix gets a new session (and so a process group) without a controlling
//! terminal, Windows a kill-on-close job. Windows starts the
//! child suspended, assigns it to the job, and only then resumes its primary
//! thread. Dropping the owner terminates descendants, including on cancellation.

use std::{
    future::{pending, Future},
    io,
    pin::pin,
    process::{ExitStatus, Output, Stdio},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _},
    process::{Child, ChildStdin, Command},
};

/// Terminates a supervised process tree.
///
/// `kill` must be idempotent and safe to call repeatedly: the run loop calls it
/// on every exit path and `Drop` calls it again.
pub trait ProcessTree: Sized + Send {
    /// Configures the command before spawn.
    fn prepare(command: &mut Command);

    fn attach(child: &tokio::process::Child) -> std::io::Result<Self>;

    fn kill(&mut self);
}

#[cfg(unix)]
pub struct SupervisedTree {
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
        rho_tools::process_tree::kill(pid);
    }
}

#[cfg(windows)]
pub struct SupervisedTree(rho_tools::process_supervision::WindowsJob);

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
/// stops waiting, as at a deadline. A process that left the tree, as a
/// daemon does, holds it up for `DRAIN_DEADLINE` at most.
pub async fn supervised_output(command: &mut Command) -> io::Result<Output> {
    run_supervised(command, None).await
}

/// [`supervised_output`] with `input` written to the command's standard
/// input, which then closes, while its output is read, so neither waits on
/// a full pipe.
pub async fn supervised_output_with_input(
    command: &mut Command,
    input: Vec<u8>,
) -> io::Result<Output> {
    run_supervised(command, Some(input)).await
}

/// [`supervised_output`] of a command that may print much: `take` gets its
/// standard output as it comes, and the answer holds none of it.
pub async fn supervised_feed(
    command: &mut Command,
    mut take: impl FnMut(&[u8]),
) -> io::Result<Output> {
    let (mut child, tree) = spawn(command.stdout(Stdio::piped()).stderr(Stdio::piped()))?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let mut errors = Vec::new();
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
    let pipes = async { tokio::try_join!(feed, read_all(stderr, &mut errors)).map(|_| ()) };
    let status = run_to_end(child, tree, pipes, pending()).await??;
    Ok(Output {
        status,
        stdout: Vec::new(),
        stderr: errors,
    })
}

/// How much [`supervised_feed`] reads at once: what a pipe holds on Linux.
const FEED_BYTES: usize = 64 << 10;

/// How long after a command ended its output is still read.
/// What it printed is in the pipe by then and takes milliseconds to read;
/// only a process that left its tree keeps the pipe open longer.
const DRAIN_DEADLINE: Duration = Duration::from_secs(1);

/// How much of what a command prints [`supervised_output_capped`] reads.
#[derive(Clone, Copy, Debug)]
pub struct OutputCaps {
    /// The most bytes of standard output; one more ends the command.
    pub stdout: usize,
    /// How much of the end of its error output is kept, in bytes. The rest
    /// is read and dropped.
    pub stderr_tail: usize,
}

/// Why [`supervised_output_capped`] has no output.
#[derive(Debug)]
pub enum CappedError {
    Io(io::Error),
    /// It printed more than [`OutputCaps::stdout`], and was killed.
    TooLong,
}

/// Why [`supervised_output_head`] has no output.
#[derive(Debug)]
pub enum HeadError<S> {
    /// It didn't start.
    Spawn(io::Error),
    Io(io::Error),
    /// The caller's `stop` came first, and it was killed.
    Stopped(S),
}

/// [`supervised_output_with_input`] for a program that may print anything:
/// it reads no more than `caps` allows. Everything the command started is
/// killed as soon as the command itself ends, so one it left behind holding
/// its output open keeps no caller waiting.
pub async fn supervised_output_capped(
    command: &mut Command,
    input: Vec<u8>,
    caps: OutputCaps,
) -> Result<Output, CappedError> {
    supervised_output_streamed(command, input, caps, |_| ()).await
}

/// [`supervised_output_capped`] that also hands `on_printed` each piece of
/// standard output as it is read, for a program that waits for someone who
/// has to see what it printed.
pub async fn supervised_output_streamed(
    command: &mut Command,
    input: Vec<u8>,
    caps: OutputCaps,
    on_printed: impl FnMut(&[u8]),
) -> Result<Output, CappedError> {
    let (mut child, tree) = spawn_piped(command).map_err(CappedError::Io)?;
    let (mut printed, mut tail) = (Vec::new(), Vec::new());
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let pipes = async {
        tokio::try_join!(
            async {
                write_input(stdin, &input).await;
                Ok(())
            },
            read_whole(stdout, caps.stdout, &mut printed, on_printed),
            async {
                read_tail(stderr, caps.stderr_tail, &mut tail)
                    .await
                    .map_err(CappedError::Io)
            },
        )
        .map(|_| ())
    };
    let status = run_to_end(child, tree, pipes, pending())
        .await?
        .map_err(CappedError::Io)?;
    Ok(Output {
        status,
        stdout: printed,
        stderr: tail,
    })
}

/// [`supervised_output_capped`] for a program that may print past
/// [`OutputCaps::stdout`]: the rest is read and dropped, and the program goes
/// on. Ends it once `stop` resolves, as at a deadline, unless the program
/// itself ended before.
pub async fn supervised_output_head<S>(
    command: &mut Command,
    input: &[u8],
    caps: OutputCaps,
    stop: impl Future<Output = S>,
) -> Result<Output, HeadError<S>> {
    let (mut child, tree) = spawn_piped(command).map_err(HeadError::Spawn)?;
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let pipes = async {
        tokio::try_join!(
            async {
                write_input(stdin, input).await;
                Ok(())
            },
            read_head(stdout, caps.stdout, &mut head),
            read_tail(stderr, caps.stderr_tail, &mut tail),
        )
        .map(|_| ())
        .map_err(HeadError::Io)
    };
    let stop = async { HeadError::Stopped(stop.await) };
    let status = run_to_end(child, tree, pipes, stop).await?;
    Ok(Output {
        status: status.map_err(HeadError::Io)?,
        stdout: head,
        stderr: tail,
    })
}

/// Starts `command` in a tree of its own, with all three streams piped.
fn spawn_piped(command: &mut Command) -> io::Result<(Child, SupervisedTree)> {
    spawn(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
}

/// Starts `command` in a tree of its own.
fn spawn(command: &mut Command) -> io::Result<(Child, SupervisedTree)> {
    SupervisedTree::prepare(command);
    let child = command.spawn()?;
    let tree = SupervisedTree::attach(&child)?;
    Ok((child, tree))
}

/// How `child` ended, while `pipes` feeds and reads it. What it started is
/// killed once it ends, and `pipes` then has [`DRAIN_DEADLINE`] left. `stop`
/// or a failure of `pipes` before that kills all of it.
async fn run_to_end<E>(
    mut child: Child,
    mut tree: SupervisedTree,
    pipes: impl Future<Output = Result<(), E>>,
    stop: impl Future<Output = E>,
) -> Result<io::Result<ExitStatus>, E> {
    let (mut pipes, mut stop) = (pin!(pipes), pin!(stop));
    let mut open = true;
    let status = loop {
        tokio::select! {
            biased;
            status = child.wait() => break status,
            read = &mut pipes, if open => {
                read?;
                open = false;
            }
            why = &mut stop => return Err(why),
        }
    };
    tree.kill();
    if open {
        if let Ok(read) = tokio::time::timeout(DRAIN_DEADLINE, pipes).await {
            read?;
        }
    }
    Ok(status)
}

async fn write_input(stdin: Option<ChildStdin>, input: &[u8]) {
    if let Some(mut stdin) = stdin {
        // A child that exits without reading all of it says why itself.
        let _ = stdin.write_all(input).await;
    }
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

/// Reads all `pipe` gives into `read`.
async fn read_all(pipe: Option<impl AsyncRead + Unpin>, read: &mut Vec<u8>) -> io::Result<()> {
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(read).await?;
    }
    Ok(())
}

/// Reads all `pipe` gives, keeping the first `most` bytes in `head`.
async fn read_head(
    pipe: Option<impl AsyncRead + Unpin>,
    most: usize,
    head: &mut Vec<u8>,
) -> io::Result<()> {
    if let Some(mut pipe) = pipe {
        while pipe.read_buf(head).await? > 0 {
            head.truncate(most);
        }
    }
    Ok(())
}

/// Reads all `pipe` gives, keeping the last `most` bytes in `tail`.
async fn read_tail(
    pipe: Option<impl AsyncRead + Unpin>,
    most: usize,
    tail: &mut Vec<u8>,
) -> io::Result<()> {
    if let Some(mut pipe) = pipe {
        while pipe.read_buf(tail).await? > 0 {
            tail.drain(..tail.len().saturating_sub(most));
        }
    }
    Ok(())
}

/// How `command` ended, run as [`supervised_output`] runs one but with what
/// it prints discarded unread, as when that is a secret.
pub async fn supervised_status(command: &mut Command) -> io::Result<ExitStatus> {
    let (mut child, _tree) = spawn(command.stdout(Stdio::null()).stderr(Stdio::null()))?;
    child.wait().await
}

async fn run_supervised(command: &mut Command, input: Option<Vec<u8>>) -> io::Result<Output> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let (mut child, tree) = spawn(command.stdout(Stdio::piped()).stderr(Stdio::piped()))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (mut printed, mut errors) = (Vec::new(), Vec::new());
    let pipes = async {
        tokio::try_join!(
            async {
                write_input(stdin, &input.unwrap_or_default()).await;
                Ok(())
            },
            read_all(stdout, &mut printed),
            read_all(stderr, &mut errors),
        )
        .map(|_| ())
    };
    let status = run_to_end(child, tree, pipes, pending()).await??;
    Ok(Output {
        status,
        stdout: printed,
        stderr: errors,
    })
}

/// Kills the process group `leader` leads, with all it started in it: for
/// a child started in a group or session of its own, by the id it had
/// (`Child::id`, `None` once reaped), as the login shell and a clone stop.
#[cfg(unix)]
pub fn kill_group(leader: Option<u32>) {
    signal_group(leader, libc::SIGKILL);
}

/// Sends `signal` to the process group `leader` leads, as [`kill_group`]
/// does; signal 0 sends none. Answers whether the group had a member.
#[cfg(unix)]
pub fn signal_group(leader: Option<u32>, signal: libc::c_int) -> bool {
    let Some(group) = leader.and_then(|id| libc::pid_t::try_from(id).ok()) else {
        return false;
    };
    // SAFETY: killpg takes no pointers. The group is the child's: no
    // process takes its id while the group has members, and once it has
    // none, killpg finds nothing to signal.
    unsafe { libc::killpg(group, signal) == 0 }
}

#[cfg(all(test, unix))]
#[path = "supervised_command_tests.rs"]
mod tests;
