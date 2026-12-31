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
//! to its jobs, and what is left of their groups after a grace is killed;
//! on Windows the shell is killed and its console closed, which ends what
//! is attached to it. A job that left the shell's session (`setsid`) is
//! beyond either, as it is beyond ssh's.

use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    time::Duration,
};

use anyhow::{Context as _, Result};
use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use rho_protocol::{methods::HOST_SHELL_INPUT_MAX_BYTES, ClientEnvironment, HostStreamWriter};
use tokio::{
    sync::{mpsc as tokio_mpsc, oneshot, OwnedSemaphorePermit, Semaphore},
    time::Instant,
};

/// The most bytes one read of the pseudo-terminal takes. Up to three reads
/// wait on top of the stream's 64 KiB (the reader's, the one handed over,
/// and the one being written to the stream), so a person interrupting a
/// flood sees up to 24 KiB more.
//
// As rho's other PTY sessions read; a Linux pty answered 4 KiB a read for `ls -la
// /usr/bin` (206 KB in 52 reads), so a larger buffer would rarely fill.
const READ_BYTES: usize = 8 * 1024;

/// The most bytes the writer writes at once, between which it looks
/// whether the shell's stream ended.
//
// Once the stream ended, the daemon empties the terminal's input queue,
// so a write waiting for room there completes, as long as it fits an empty
// queue: Linux's holds 4 KiB (N_TTY_BUF_SIZE), macOS's a 1 KiB line
// (MAX_CANON).
const WRITE_BYTES: usize = 512;

/// How long, all told, the drain of an exited shell waits for the terminal
/// to print more, before its stream ends without the rest. Waiting for the
/// client to read does not count.
//
// Once a bash or zsh login shell exited, its pty read EIO within 1.1 ms
// (20 runs, Linux); what still prints past this is a job the shell left,
// which ssh, too, stops relaying when the shell exits.
const EXIT_DRAIN: Duration = Duration::from_millis(100);

/// The most an exited shell's drain relays, so a job the shell left
/// flooding its terminal cannot hold the stream open.
//
// What the shell printed before it exited and the client has not read
// waits in the pty, which holds 20480 bytes (Linux, 3 runs), and in two
// reads of READ_BYTES: 36 KiB. This is a tripwire well above that.
const EXIT_DRAIN_BYTES: usize = 64 * 1024;

/// How long a hung-up shell and its foreground job have to exit on their
/// `SIGHUP`, before what is left of their groups is killed.
//
// bash and zsh login shells, with a job in the foreground and one in the
// background, exited 0.3 to 3.8 ms after it (20 runs, Linux); a job's own
// cleanup, such as vim preserving its swap file, gets the rest.
#[cfg(unix)]
pub(super) const HANGUP_GRACE: Duration = Duration::from_millis(500);

/// How often the hang-up looks whether the groups it signalled still have
/// members. A shell is gone within one look (see [`HANGUP_GRACE`]).
#[cfg(unix)]
const HANGUP_POLL: Duration = Duration::from_millis(10);

/// What starts a shell.
pub(super) struct Spawn {
    pub(super) program: PathBuf,
    pub(super) args: &'static [&'static str],
    pub(super) folder: PathBuf,
    /// Its whole environment.
    pub(super) environment: ClientEnvironment,
    pub(super) columns: u16,
    pub(super) rows: u16,
    /// How long it has to exit once hung up on: [`HANGUP_GRACE`], but in
    /// tests.
    #[cfg(unix)]
    pub(super) hangup_grace: Duration,
}

pub(super) enum Output<'a> {
    Stream(&'a mut HostStreamWriter),
    Kept(&'a super::kept::History),
}

impl Output<'_> {
    async fn closed(&self) {
        match self {
            Self::Stream(writer) => writer.closed().await,
            Self::Kept(history) => history.stop.cancelled().await,
        }
    }

    async fn write(&mut self, bytes: Vec<u8>) -> Result<(), rho_protocol::HostStreamClosed> {
        match self {
            Self::Stream(writer) => writer.write(bytes).await,
            Self::Kept(history) => {
                history.append(&bytes);
                Ok(())
            }
        }
    }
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

/// The calls' handle on one running shell: where what is typed into it,
/// and its resizes, go, and what runs in its foreground.
#[derive(Clone)]
pub(super) struct Handle {
    #[cfg(unix)]
    pid: Option<u32>,
    requested: Arc<Mutex<(u16, u16)>>,
    requests: mpsc::Sender<Request>,
    /// The terminal, shared with the shell's task and its writer: where
    /// [`Self::foreground`] finds the foreground job.
    #[cfg(unix)]
    master: Shared,
    /// A permit per typed byte the writer has not written, of
    /// [`HOST_SHELL_INPUT_MAX_BYTES`]; each write's permits go back as it
    /// is written, or dropped with a writer that stopped.
    room: Arc<Semaphore>,
}

/// Input refused: `asked` bytes more than the shell's input holds unread,
/// with `queued` there.
pub(super) struct InputFull {
    pub(super) queued: u64,
    pub(super) asked: u64,
}

/// What the writer does next.
enum Request {
    Write(Vec<u8>, OwnedSemaphorePermit),
    Resize { columns: u16, rows: u16 },
}

impl Handle {
    /// Queues `bytes` for the shell, unless that would hold more than
    /// [`HOST_SHELL_INPUT_MAX_BYTES`] of its input unwritten. Never blocks.
    pub(super) fn write(&self, bytes: Vec<u8>) -> Result<(), InputFull> {
        let full = || InputFull {
            queued: u64::from(HOST_SHELL_INPUT_MAX_BYTES) - self.room.available_permits() as u64,
            asked: bytes.len() as u64,
        };
        let asked = u32::try_from(bytes.len()).map_err(|_| full())?;
        let permit = Arc::clone(&self.room)
            .try_acquire_many_owned(asked)
            .map_err(|_| full())?;
        self.send(Request::Write(bytes, permit));
        Ok(())
    }

    pub(super) fn resize(&self, columns: u16, rows: u16) {
        self.send(Request::Resize { columns, rows });
        *self.requested.lock().unwrap_or_else(|e| e.into_inner()) = (columns, rows);
    }

    pub(super) fn requested(&self) -> (u16, u16) {
        *self.requested.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Job-control shells give the foreground to another group while
    // waiting for it. With no way to tell (including ConPTY), wait.
    pub(super) fn blocks_upgrade(&self) -> bool {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            let group = lock(&self.master)
                .as_ref()
                .and_then(|pty| pty.process_group_leader());
            return group.and_then(|id| u32::try_from(id).ok()) != Some(pid);
        }
        true
    }

    /// The name of the program in the foreground of the shell's terminal,
    /// where the machine says: its process group's leader's.
    pub(super) fn foreground(&self) -> Option<String> {
        #[cfg(unix)]
        {
            let leader = lock(&self.master).as_ref()?.process_group_leader()?;
            program_name(leader)
        }
        // A console has no foreground job.
        #[cfg(not(unix))]
        None
    }

    /// Hands `request` to the writer, which drops it once the shell is
    /// gone: the shell took it and did nothing, as the protocol says of an
    /// ended shell.
    fn send(&self, request: Request) {
        let _ = self.requests.send(request);
    }
}

/// A running shell and its threads' ends.
pub(super) struct Terminal {
    /// One read at a time from the reader thread; closed at the end of
    /// what the shell prints.
    printed: tokio_mpsc::Receiver<Vec<u8>>,
    exit: oneshot::Receiver<std::io::Result<portable_pty::ExitStatus>>,
    #[cfg(windows)]
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// The shell's process id, which leads its session and group.
    #[cfg(unix)]
    pid: Option<u32>,
    /// [`Spawn::hangup_grace`].
    #[cfg(unix)]
    hangup_grace: Duration,
    /// Stops the reader and writer as the terminal drops: before
    /// `master`, which keeps the terminal's name this one's while it wakes
    /// them.
    _stop: Stop,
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
    pub(super) fn start(spawn: Spawn) -> Result<(Self, Handle)> {
        let Spawn {
            program,
            args,
            folder,
            environment,
            columns,
            rows,
            #[cfg(unix)]
            hangup_grace,
        } = spawn;
        let pair = native_pty_system()
            .openpty(size(columns, rows))
            .context("no pseudo-terminal")?;
        let reader = pair
            .master
            .try_clone_reader()
            .context("no reader of the pseudo-terminal")?;
        let writer = pair
            .master
            .take_writer()
            .context("no writer of the pseudo-terminal")?;
        let mut command = CommandBuilder::new(&program);
        command.args(args);
        command.cwd(&folder);
        command.env_clear();
        for (name, value) in environment.iter() {
            command.env(name, value);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("{} did not start", program.display()))?;
        drop(pair.slave);
        // Should a thread not start, the shell is hung up on as this drops.
        let mut started = Started(Some(child.clone_killer()));
        #[cfg(unix)]
        let pid = child.process_id();
        #[cfg(windows)]
        let killer = child.clone_killer();
        let stop = Stop {
            stopped: Arc::new(AtomicBool::new(false)),
            #[cfg(unix)]
            terminal: pair.master.tty_name(),
        };
        let master: Shared = Arc::new(Mutex::new(Some(pair.master)));
        let room = Arc::new(Semaphore::new(HOST_SHELL_INPUT_MAX_BYTES as usize));
        let printed = read_from(reader, Arc::clone(&stop.stopped))?;
        let requests = write_to(writer, Arc::clone(&master), Arc::clone(&stop.stopped))?;
        let exit = wait_for(child)?;
        started.0 = None;
        let terminal = Self {
            printed,
            exit,
            #[cfg(windows)]
            killer,
            #[cfg(unix)]
            pid,
            #[cfg(unix)]
            hangup_grace,
            _stop: stop,
            master,
        };
        let handle = Handle {
            requested: Arc::new(Mutex::new((columns, rows))),
            #[cfg(unix)]
            pid,
            requests,
            #[cfg(unix)]
            master: Arc::clone(&terminal.master),
            room,
        };
        Ok((terminal, handle))
    }

    /// Relays what the shell prints to `output`, a read at a time as the
    /// stream has room, until the shell ends, or the client closes the
    /// stream or leaves, which hangs up on the shell. Ends the stream as
    /// the shell ended, and answers how.
    pub(super) async fn run(self, mut output: HostStreamWriter) -> Ending {
        let ending = self.run_to(&mut Output::Stream(&mut output)).await;
        match &ending {
            Ending::Exited(code) => output.exited(*code),
            Ending::Signaled(signal) => output.signaled(signal.clone()),
            Ending::Failed(why) => output.fail(why.clone()),
            // The client closed the stream: nobody reads how it ended.
            Ending::Closed => drop(output),
        }
        ending
    }

    pub(super) async fn run_to(mut self, output: &mut Output<'_>) -> Ending {
        match self.relay(output).await {
            Some(status) => {
                self.drain(output).await;
                ending_of(status)
            }
            None => {
                self.hang_up().await;
                Ending::Closed
            }
        }
    }

    /// Relays what the shell prints until it exits, answering how, or the
    /// client closes the stream: `None`.
    async fn relay(
        &mut self,
        output: &mut Output<'_>,
    ) -> Option<Result<std::io::Result<portable_pty::ExitStatus>, oneshot::error::RecvError>> {
        loop {
            tokio::select! {
                // An exit first, so a shell the client closed as it exited
                // is not signalled once reaped, its id free for another.
                biased;
                status = &mut self.exit => return Some(status),
                () = output.closed() => return None,
                Some(bytes) = self.printed.recv() => {
                    if output.write(bytes).await.is_err() {
                        return None;
                    }
                }
            }
        }
    }

    /// Relays what the exited shell printed last: until its terminal
    /// closes, it went [`EXIT_DRAIN`] waiting for more, or it relayed
    /// [`EXIT_DRAIN_BYTES`].
    async fn drain(&mut self, output: &mut Output<'_>) {
        // ConPTY ends the output only once the console closes, which
        // writes out what it holds.
        #[cfg(windows)]
        close_console(&self.master);
        let mut waiting = EXIT_DRAIN;
        let mut relaying = EXIT_DRAIN_BYTES;
        while !waiting.is_zero() && relaying > 0 {
            let asked = Instant::now();
            let Ok(Some(bytes)) = tokio::time::timeout(waiting, self.printed.recv()).await else {
                return;
            };
            waiting = waiting.saturating_sub(asked.elapsed());
            relaying = relaying.saturating_sub(bytes.len());
            if output.write(bytes).await.is_err() {
                return;
            }
        }
    }

    /// Hangs up on the shell, as closing its terminal does, and kills what
    /// is left of it.
    #[cfg(unix)]
    async fn hang_up(mut self) {
        let foreground = lock(&self.master)
            .as_ref()
            .and_then(|master| master.process_group_leader())
            .and_then(|group| u32::try_from(group).ok());
        let mut groups = vec![self.pid, foreground];
        groups.dedup();
        for group in &groups {
            signal_group(*group, libc::SIGHUP);
        }
        let grace = Instant::now() + self.hangup_grace;
        let mut poll = tokio::time::interval(HANGUP_POLL);
        while Instant::now() < grace && groups.iter().any(|group| signal_group(*group, 0)) {
            // Reading on, so a job that prints as it hangs up is not held
            // by a full terminal.
            tokio::select! {
                Some(_) = self.printed.recv() => {}
                _ = poll.tick() => {}
            }
        }
        // Only groups that still have members: an empty one's id is free
        // for another process.
        for group in groups {
            if signal_group(group, 0) {
                signal_group(group, libc::SIGKILL);
            }
        }
    }

    /// Hangs up on the shell, as closing its console does.
    #[cfg(windows)]
    async fn hang_up(mut self) {
        let _ = self.killer.kill();
        close_console(&self.master);
    }
}

/// The name of process `pid`, as `ps` shows it: on Linux its `comm`, cut
/// to 15 bytes; on macOS its name, cut to 32. `None` for a process gone,
/// or elsewhere.
#[cfg(unix)]
fn program_name(pid: libc::pid_t) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        // Read as bytes: the cut at 15 may split a character.
        let comm = std::fs::read(format!("/proc/{pid}/comm")).ok()?;
        let comm = String::from_utf8_lossy(&comm);
        Some(comm.trim_end_matches('\n').to_owned()).filter(|name| !name.is_empty())
    }
    #[cfg(target_os = "macos")]
    {
        let mut name = [0_u8; 64];
        // SAFETY: proc_name copies the process's 32-byte name into the
        // buffer, which is longer and zeroed, so the name it measures with
        // strlen ends inside it; it answers that length, or 0 for a
        // process gone.
        let written = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
        let written = usize::try_from(written)
            .ok()
            .filter(|written| *written > 0)?;
        Some(String::from_utf8_lossy(name.get(..written)?).into_owned())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

/// Hangs up on a shell whose threads did not all start, as it drops,
/// unless they did and it was disarmed (`None`).
struct Started(Option<Box<dyn ChildKiller + Send + Sync>>);

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(killer) = &mut self.0 {
            let _ = killer.kill();
        }
    }
}

/// Stops the reader and writer threads as it drops, once the shell's
/// stream ended, so they let go of their copies of the terminal: a job the
/// shell left that holds the terminal (`nohup server &`) then finds it hung
/// up, as when ssh closes it, and holds no thread of the daemon's.
struct Stop {
    /// Looked at by the threads after each read and write.
    stopped: Arc<AtomicBool>,
    /// The terminal's slave side, to wake the threads where they wait on it.
    #[cfg(unix)]
    terminal: Option<PathBuf>,
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // On Windows the console closed, which ends both its pipes.
        #[cfg(unix)]
        if let Some(terminal) = &self.terminal {
            wake(terminal);
        }
    }
}

/// Wakes the reader, waiting for the shell to print, with a byte from the
/// terminal's slave side, and the writer, waiting for room in its input,
/// by emptying that input: both then find they are stopped.
#[cfg(unix)]
fn wake(terminal: &std::path::Path) {
    use std::os::unix::{fs::OpenOptionsExt as _, io::AsRawFd as _};

    // Without O_NOCTTY a daemon leading a session with no terminal would
    // take this one as its own; non-blocking, as nothing here may wait.
    let Ok(mut slave) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(terminal)
    else {
        // No terminal left to wait on: the threads got its end.
        return;
    };
    // SAFETY: tcflush takes no pointers; the descriptor is open.
    unsafe { libc::tcflush(slave.as_raw_fd(), libc::TCIFLUSH) };
    // A full output queue already wakes the reader.
    let _ = slave.write(b"\0");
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

#[cfg(unix)]
use rho_host_process::supervised_command::signal_group;

/// Closes the console, off the runtime's threads, since ConPTY may wait
/// for its output to be read as it closes.
#[cfg(windows)]
fn close_console(master: &Shared) {
    if let Some(master) = lock(master).take() {
        tokio::task::spawn_blocking(move || drop(master));
    }
}

/// Reads what the shell prints on a thread of its own, as a read blocks,
/// handing each read over once the last was taken. On Unix the thread
/// ends at the end of the output, once the receiver is gone, or once
/// [`Stop`] stopped it. On Windows it reads on to the end, since closing a
/// console waits for its output to be read.
fn read_from(
    mut reader: Box<dyn Read + Send>,
    stopped: Arc<AtomicBool>,
) -> Result<tokio_mpsc::Receiver<Vec<u8>>> {
    let (printed, receiver) = tokio_mpsc::channel(1);
    std::thread::Builder::new()
        .name("rho-shell-read".into())
        .spawn(move || {
            let mut buffer = vec![0; READ_BYTES];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                let gone = stopped.load(Ordering::SeqCst)
                    || printed.blocking_send(buffer[..read].to_vec()).is_err();
                if gone && !cfg!(windows) {
                    return;
                }
            }
        })
        .context("no thread to read the shell")?;
    Ok(receiver)
}

/// Writes what is typed, and resizes, in the order sent, on a thread of
/// its own, as a write blocks while the program does not read. The thread
/// ends once every sender is gone, the terminal is, or [`Stop`] stopped
/// it; what it had queued drops with it, its permits going back.
fn write_to(
    mut writer: Box<dyn Write + Send>,
    master: Shared,
    stopped: Arc<AtomicBool>,
) -> Result<mpsc::Sender<Request>> {
    let (requests, received) = mpsc::channel::<Request>();
    std::thread::Builder::new()
        .name("rho-shell-write".into())
        .spawn(move || {
            for request in received {
                match request {
                    Request::Write(bytes, _written) => {
                        for chunk in bytes.chunks(WRITE_BYTES) {
                            let written = !stopped.load(Ordering::SeqCst)
                                && writer
                                    .write_all(chunk)
                                    .and_then(|()| writer.flush())
                                    .is_ok();
                            if !written {
                                return;
                            }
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

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
