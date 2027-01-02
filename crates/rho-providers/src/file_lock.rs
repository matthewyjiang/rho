//! Locks on a file between processes.
//!
//! For a lock file beside what it guards, never for the guarded file itself:
//! on Windows a locked file can't be read through another handle. Callers
//! pick how long they wait for another holder: [`FileLock::acquire`] until it
//! lets go, [`FileLock::acquire_with_retry`] for a while, and
//! [`FileLock::try_acquire`] only as long as a starting child may hold it.

use std::{fs::File, io, thread, time::Duration};

/// How often [`FileLock::try_acquire`] tries again, [`FORK_HOLD_POLL`] apart.
///
/// A child this or another process is just starting shares its open files
/// until it runs its own program, and so a lock whose holder ended without
/// unlocking. Measured for the daemon's lock: 0.43 ms at most over 15,000
/// releases, so this is a tripwire of about 100 times that. Only a lock
/// someone really holds pays it, its refusal coming that much later.
const FORK_HOLD_RETRIES: u32 = 50;
const FORK_HOLD_POLL: Duration = Duration::from_millis(1);

/// An advisory lock, released when the value is dropped.
///
/// Dropping unlocks before it closes the file: a child that is just starting
/// may still share the file, and closing alone would leave it the lock.
#[derive(Debug)]
pub struct FileLock {
    file: File,
}

impl FileLock {
    /// Blocks until `file` is locked for this holder alone.
    pub fn acquire(file: File) -> io::Result<Self> {
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(Self { file })
    }

    /// Blocks until `file` is locked beside other shared holders, such as
    /// readers, with no [`Self::acquire`] held.
    pub fn acquire_shared(file: File) -> io::Result<Self> {
        fs2::FileExt::lock_shared(&file)?;
        Ok(Self { file })
    }

    /// Takes the lock unless someone holds it, which fails as
    /// [`io::ErrorKind::WouldBlock`].
    pub fn try_acquire(file: File) -> io::Result<Self> {
        Self::acquire_with_retry(file, FORK_HOLD_RETRIES, FORK_HOLD_POLL)
    }

    /// Takes the lock, trying again `attempts` times, `delay` apart, while
    /// someone holds it. Fails as [`io::ErrorKind::WouldBlock`] after that.
    pub fn acquire_with_retry(file: File, attempts: u32, delay: Duration) -> io::Result<Self> {
        let mut remaining = attempts;
        loop {
            match fs2::FileExt::try_lock_exclusive(&file) {
                Ok(()) => return Ok(Self { file }),
                // Transient, so it costs no attempt.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if is_held(&error) => {
                    if remaining == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "another process holds the lock",
                        ));
                    }
                    remaining -= 1;
                    thread::sleep(delay);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}

/// Whether the error says that another holder has the lock. Windows has a
/// code of its own for it, which std maps to no kind.
fn is_held(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}

#[cfg(test)]
#[path = "file_lock_tests.rs"]
mod tests;
