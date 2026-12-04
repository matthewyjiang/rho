//! One shell under a pseudo-terminal (portable-pty: a pty on Unix, ConPTY
//! on Windows), relayed to its host stream.
//!
//! Reads, writes and waiting for the shell block, so a thread of its own
//! does each: the reader hands what the shell prints to [`Terminal::run`]
//! one read at a time and waits until it is taken, so while the client
//! has not read the stream's 64 KiB the reader stops, the pty fills, and
//! the program printing waits: a flood slows the shell, not the daemon.
//! The writer writes what is typed, and resizes, in the order they came.
//!
//! Closing the stream hangs up as closing a terminal does: on Unix the
//! shell and the job in the foreground hear `SIGHUP`, which a shell passes
//! to its jobs, and then both groups are killed; on Windows the shell is
//! killed and its console closed, which ends what is attached to it.

use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    time::Duration,
};

use anyhow::{Context as _, Result};
use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use rho_protocol::HostStreamWriter;
use tokio::sync::{mpsc as tokio_mpsc, oneshot};

/// The most bytes one read of the pseudo-terminal takes. What the reader
/// holds and the read it hands over wait on top of the stream's 64 KiB,
/// so a person interrupting a flood sees up to twice this more.
//
// As `crate::pty` reads; a Linux pty answered 4 KiB a read for `ls -la
// /usr/bin` (206 KB in 52 reads), so a larger buffer would rarely fill.
const READ_BYTES: usize = 8 * 1024;

/// How long a shell that exited may go on printing, from something it
/// started that still holds its terminal, before its stream ends without
/// it.
//
// Once a bash or zsh login shell exited, its pty read EIO within 1.1 ms
// (20 runs, Linux); what still prints past this is a job the shell left,
// which ssh, too, stops relaying when the shell exits.
const EXIT_DRAIN: Duration = Duration::from_millis(100);

/// How long a hung-up shell has to exit on its `SIGHUP`, passing it to its
/// jobs, before its group and the foreground job's are killed.
//
// bash and zsh login shells, with a job in the foreground and one in the
// background, exited 0.3 to 3.8 ms after it (20 runs, Linux).
#[cfg(unix)]
const HANGUP_GRACE: Duration = Duration::from_millis(500);

/// What starts a shell.
pub(super) struct Spawn {
    pub(super) program: PathBuf,
    pub(super) folder: PathBuf,
    /// Its whole environment.
    pub(super) environment: Vec<(String, String)>,
    pub(super) columns: u16,
    pub(super) rows: u16,
    /// Typed bytes queued that the writer has not written, which it lowers
    /// as it writes them.
    pub(super) queued: Arc<AtomicU64>,
}

/// What the writer does next.
pub(super) enum Request {
    Write(Vec<u8>),
    Resize { columns: u16, rows: u16 },
}

/// How a shell's stream ended.
#[derive(Debug)]
pub(super) enum Ending {
    Exited(u32),
    /// By the signal, as the machine describes it.
    Signaled(String),
    /// The daemon lost the pseudo-terminal or the shell.
    Failed(String),
    /// The client closed its stream, or left, and the shell was hung up on.
    Closed,
}

/// A running shell and its threads' ends.
pub(super) struct Terminal {
    requests: mpsc::Sender<Request>,
    /// One read at a time from the reader thread; closed at the end of
    /// what the shell prints.
    printed: tokio_mpsc::Receiver<Vec<u8>>,
    exit: oneshot::Receiver<std::io::Result<portable_pty::ExitStatus>>,
    #[cfg_attr(unix, allow(dead_code))]
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// The shell's process id, which leads its session and group on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    pid: Option<u32>,
    /// Shared with the writer, which resizes it. Taken to close the
    /// console on Windows.
    master: Shared,
}

type Shared = Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>;

fn lock(master: &Shared) -> MutexGuard<'_, Option<Box<dyn MasterPty + Send>>> {
    master
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Terminal {
    /// Starts `spawn`'s program under a pseudo-terminal, and the threads
    /// that read, write and wait for it. Blocks: call it off the runtime's
    /// threads.
    pub(super) fn start(spawn: Spawn) -> Result<Self> {
        let Spawn {
            program,
            folder,
            environment,
            columns,
            rows,
            queued,
        } = spawn;
        if !folder.is_dir() {
            anyhow::bail!("{} isn't a folder", folder.display());
        }
        let pair = native_pty_system()
            .openpty(size(columns, rows))
            .context("no pseudo-terminal")?;
        let mut command = CommandBuilder::new(&program);
        // A login shell, as sshd starts one; sh, bash, zsh and fish all
        // read `-l`.
        #[cfg(unix)]
        command.arg("-l");
        command.cwd(&folder);
        command.env_clear();
        for (name, value) in &environment {
            command.env(name, value);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("{} did not start", program.display()))?;
        drop(pair.slave);
        let killer = child.clone_killer();
        let pid = child.process_id();
        // From here on a failure hangs up on the shell as it drops.
        let mut started = Started {
            killer: Some(child.clone_killer()),
        };
        let reader = pair
            .master
            .try_clone_reader()
            .context("no reader of the pseudo-terminal")?;
        let writer = pair
            .master
            .take_writer()
            .context("no writer of the pseudo-terminal")?;
        let master: Shared = Arc::new(Mutex::new(Some(pair.master)));
        let printed = read_from(reader)?;
        let requests = write_to(writer, Arc::clone(&master), queued)?;
        let exit = wait_for(child)?;
        started.killer = None;
        Ok(Self {
            requests,
            printed,
            exit,
            killer,
            pid,
            master,
        })
    }

    /// Where input and resizes go.
    pub(super) fn requests(&self) -> mpsc::Sender<Request> {
        self.requests.clone()
    }

    /// Relays what the shell prints to `output`, a read at a time as the
    /// stream has room, until the shell ends, or the client closes the
    /// stream or leaves, which hangs up on the shell. Ends the stream as
    /// the shell ended, and answers how.
    pub(super) async fn run(mut self, mut output: HostStreamWriter) -> Ending {
        let status = loop {
            tokio::select! {
                printed = self.printed.recv() => match printed {
                    Some(bytes) => {
                        if output.write(bytes).await.is_err() {
                            return self.hang_up().await;
                        }
                    }
                    // Its terminal closed; its exit follows.
                    None => break tokio::select! {
                        status = &mut self.exit => status,
                        () = output.closed() => return self.hang_up().await,
                    },
                },
                status = &mut self.exit => break status,
                () = output.closed() => return self.hang_up().await,
            }
        };
        let ending = ending_of(status);
        self.drain(&mut output).await;
        match &ending {
            Ending::Exited(code) => output.exited(*code),
            Ending::Signaled(signal) => output.signaled(signal.clone()),
            Ending::Failed(why) => output.fail(why.clone()),
            // Not an exit's: dropping the writer fails the stream.
            Ending::Closed => {}
        }
        ending
    }

    /// Relays what the exited shell printed last: until its terminal
    /// closes, or nothing came for [`EXIT_DRAIN`].
    async fn drain(&mut self, output: &mut HostStreamWriter) {
        // ConPTY ends the output only once the console closes, which
        // writes out what it holds.
        #[cfg(windows)]
        close_console(&self.master);
        while let Ok(Some(bytes)) = tokio::time::timeout(EXIT_DRAIN, self.printed.recv()).await {
            if output.write(bytes).await.is_err() {
                return;
            }
        }
    }

    /// Hangs up on the shell, as closing its terminal does, and kills what
    /// is left of it.
    async fn hang_up(mut self) -> Ending {
        #[cfg(unix)]
        {
            let foreground = lock(&self.master)
                .as_ref()
                .and_then(|master| master.process_group_leader())
                .and_then(|group| u32::try_from(group).ok());
            let groups = [self.pid, foreground];
            signal_groups(groups, libc::SIGHUP);
            let _ = tokio::time::timeout(HANGUP_GRACE, &mut self.exit).await;
            signal_groups(groups, libc::SIGKILL);
        }
        // On Unix the groups' signals did this, and the shell may be
        // reaped by now, its id another process's.
        #[cfg(windows)]
        {
            let _ = self.killer.kill();
            close_console(&self.master);
        }
        Ending::Closed
    }
}

/// Hangs up on a shell that failed to start fully, as it drops.
struct Started {
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
}

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(killer) = &mut self.killer {
            let _ = killer.kill();
        }
    }
}

fn size(columns: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols: columns,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// How the shell ended, from what waiting for it answered.
fn ending_of(
    status: Result<std::io::Result<portable_pty::ExitStatus>, oneshot::error::RecvError>,
) -> Ending {
    match status {
        Ok(Ok(status)) => match status.signal() {
            Some(signal) => Ending::Signaled(signal.to_owned()),
            None => Ending::Exited(status.exit_code()),
        },
        Ok(Err(error)) => Ending::Failed(format!("waiting for the shell failed: {error}")),
        Err(_) => Ending::Failed("the thread waiting for the shell stopped".to_owned()),
    }
}

/// Sends `signal` to each process group `groups` names, once.
#[cfg(unix)]
fn signal_groups(groups: [Option<u32>; 2], signal: libc::c_int) {
    let [shell, foreground] = groups;
    let foreground = foreground.filter(|group| Some(*group) != shell);
    for group in [shell, foreground]
        .into_iter()
        .flatten()
        .filter_map(|group| libc::pid_t::try_from(group).ok())
    {
        // SAFETY: killpg takes no pointers. Each group is the shell's or
        // its terminal's foreground job's, which keep their ids while they
        // have members; one with none finds nothing to signal.
        unsafe { libc::killpg(group, signal) };
    }
}

/// Closes the console, off the runtime's threads, since ConPTY may wait
/// for its output to be read as it closes.
#[cfg(windows)]
fn close_console(master: &Shared) {
    if let Some(master) = lock(master).take() {
        tokio::task::spawn_blocking(move || drop(master));
    }
}

/// Reads what the shell prints on a thread of its own, as a read blocks,
/// handing each read over once the last was taken. The thread ends at the
/// end of the output, or on Unix once the receiver is gone. On Windows it
/// reads on to the end, since closing a console waits for its output to
/// be read.
fn read_from(mut reader: Box<dyn Read + Send>) -> Result<tokio_mpsc::Receiver<Vec<u8>>> {
    let (printed, receiver) = tokio_mpsc::channel(1);
    std::thread::Builder::new()
        .name("rho-shell-read".into())
        .spawn(move || {
            let mut buffer = vec![0; READ_BYTES];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                if printed.blocking_send(buffer[..read].to_vec()).is_err() && !cfg!(windows) {
                    return;
                }
            }
        })
        .context("no thread to read the shell")?;
    Ok(receiver)
}

/// Writes what is typed, and resizes, in the order sent, on a thread of
/// its own, as a write blocks while the program does not read. The thread
/// ends once every sender is gone or the terminal is.
fn write_to(
    mut writer: Box<dyn Write + Send>,
    master: Shared,
    queued: Arc<AtomicU64>,
) -> Result<mpsc::Sender<Request>> {
    let (requests, received) = mpsc::channel::<Request>();
    std::thread::Builder::new()
        .name("rho-shell-write".into())
        .spawn(move || {
            for request in received {
                match request {
                    Request::Write(bytes) => {
                        let written = writer.write_all(&bytes).and_then(|()| writer.flush());
                        queued.fetch_sub(bytes.len() as u64, Ordering::AcqRel);
                        if written.is_err() {
                            return;
                        }
                    }
                    Request::Resize { columns, rows } => {
                        if let Some(master) = lock(&master).as_ref() {
                            // A resize the terminal refuses changes nothing.
                            let _ = master.resize(size(columns, rows));
                        }
                    }
                }
            }
        })
        .context("no thread to write to the shell")?;
    Ok(requests)
}

/// Waits for the shell to exit on a thread of its own, reaping it.
fn wait_for(
    mut child: Box<dyn Child + Send + Sync>,
) -> Result<oneshot::Receiver<std::io::Result<portable_pty::ExitStatus>>> {
    let (exited, exit) = oneshot::channel();
    std::thread::Builder::new()
        .name("rho-shell-wait".into())
        .spawn(move || {
            let _ = exited.send(child.wait());
        })
        .context("no thread to wait for the shell")?;
    Ok(exit)
}
