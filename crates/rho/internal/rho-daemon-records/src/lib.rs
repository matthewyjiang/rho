//! Queued record writes, typed session files and synchronous disk waits.

mod record_writer;
mod session_files;

pub use record_writer::RecordWriter;
pub use session_files::{name_of, SessionFiles};
use tokio::runtime::{Handle, RuntimeFlavor};

/// Runs `work`, which blocks, on this thread, letting a runtime worker's
/// other tasks move to another thread first. The calling task waits for it.
pub fn in_place<T>(work: impl FnOnce() -> T) -> T {
    match Handle::try_current().map(|handle| handle.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(work),
        // It panics on a current-thread runtime, which has no other thread.
        _ => work(),
    }
}
