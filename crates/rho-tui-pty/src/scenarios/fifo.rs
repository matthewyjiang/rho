//! A FIFO a command blocks on until the scenario releases it or ends it: the
//! command's read waits in the real process, with no polling shell and no
//! timing-based release.

use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::{ErrorKind, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};

use super::{SETTLE, STREAM};
use crate::PtyHarness;

/// Creates the FIFO at `path`. A command that reads it blocks until
/// [`release`] writes to it.
pub(super) fn create(path: &Path) -> Result<()> {
    let fifo = CString::new(path.as_os_str().as_bytes())?;
    let created = unsafe { libc::mkfifo(fifo.as_ptr(), libc::S_IRUSR | libc::S_IWUSR) };
    if created != 0 {
        return Err(std::io::Error::last_os_error()).context("create release FIFO");
    }
    Ok(())
}

/// Writes `release` to the FIFO at `path` once a command reads it, which
/// lets one reader go on.
pub(super) fn release(harness: &mut PtyHarness, path: &Path) -> Result<()> {
    open_writer(harness, path)?
        .write_all(b"release\n")
        .context("release the command reading the FIFO")
}

/// Opens the FIFO at `path` for writing once a command reads it. The command
/// stays blocked on its read while the writer is open and writes nothing.
pub(super) fn open_writer(harness: &mut PtyHarness, path: &Path) -> Result<File> {
    let deadline = Instant::now() + STREAM.duration;
    loop {
        match OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        {
            Ok(writer) => return Ok(writer),
            Err(error)
                if error.raw_os_error() == Some(libc::ENXIO)
                    || error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => return Err(error).context("open release FIFO"),
        }
        ensure!(
            harness.is_running() && Instant::now() < deadline,
            "no command opened its release FIFO {}:\n{}",
            path.display(),
            harness.screen().debug_dump()
        );
        // Poll PTY output while waiting on the explicit reader-ready condition.
        harness.pump(Duration::from_millis(25));
    }
}

/// Waits until no process has the FIFO behind `writer` open for reading.
pub(super) fn wait_for_reader_exit(harness: &mut PtyHarness, writer: &File) -> Result<()> {
    let deadline = Instant::now() + SETTLE.duration;
    loop {
        let mut gate = libc::pollfd {
            fd: writer.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: `gate` is one valid `pollfd`, and `writer` keeps its
        // descriptor open. A zero timeout returns at once.
        let ready = unsafe { libc::poll(&mut gate, 1, 0) };
        // Linux reports a reader that is gone as an error, macOS as a hang-up.
        if ready > 0 && gate.revents & (libc::POLLERR | libc::POLLHUP) != 0 {
            return Ok(());
        }
        ensure!(
            harness.is_running() && Instant::now() < deadline,
            "a command still reads the FIFO:\n{}",
            harness.screen().debug_dump()
        );
        harness.pump(Duration::from_millis(25));
    }
}
