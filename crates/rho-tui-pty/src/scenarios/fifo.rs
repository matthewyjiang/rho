//! A FIFO a command blocks on until the scenario releases it or ends it: the
//! command's read waits in the real process, with no polling shell and no
//! timing-based release.

use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    io::Write,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};

use super::{SETTLE, STREAM};
use crate::PtyHarness;

/// Creates the FIFO at `path`. A command that reads it blocks until
/// [`release`] writes to it or something ends the command.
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
        if let Some(writer) = try_open_writer(path)? {
            return Ok(writer);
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

/// Waits until no process has the FIFO at `path` open for reading. Keep the
/// writer from [`open_writer`] open meanwhile, or its closing is what ends
/// the command. Polling that writer would not do: macOS reports no hang-up
/// on it once the reader is gone.
pub(super) fn wait_for_reader_exit(harness: &mut PtyHarness, path: &Path) -> Result<()> {
    let deadline = Instant::now() + SETTLE.duration;
    while try_open_writer(path)?.is_some() {
        ensure!(
            harness.is_running() && Instant::now() < deadline,
            "a command still reads the FIFO {}:\n{}",
            path.display(),
            harness.screen().debug_dump()
        );
        harness.pump(Duration::from_millis(25));
    }
    Ok(())
}

/// Opens the FIFO at `path` for writing, or returns `None` when no process
/// has it open for reading.
fn try_open_writer(path: &Path) -> Result<Option<File>> {
    match OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(writer) => Ok(Some(writer)),
        Err(error) if error.raw_os_error() == Some(libc::ENXIO) => Ok(None),
        Err(error) => Err(error).context("open release FIFO"),
    }
}
