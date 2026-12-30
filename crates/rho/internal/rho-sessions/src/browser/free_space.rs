//! How much is free where the browser's downloads are kept.

use rho_browser::downloads::{Free, Resource};
use std::io;
use std::path::Path;

/// What downloads leave free, as uploads do. It is over six times what a
/// download of unstated size was seen to get between two looks at it: 77 MB
/// in 50 ms, over loopback (chrome-headless-shell 158, Linux). Up to half of
/// it may go while the space of a cancelled download comes back.
pub(super) const FREE_RESERVE: u64 = 512 << 20;

/// What is free for files in `dir`: the space on its file system or, where
/// Linux keeps the files in memory, the memory available if that is less.
/// Such a file system says how far it is from its own size limit, by default
/// half the machine's memory, however little memory is left.
pub(super) fn free_space(dir: &Path) -> io::Result<Free> {
    let file_system = fs2::statvfs(dir)?;
    // ramfs has no size limit, and says it has 0 bytes with 0 free.
    let space = (file_system.total_space() > 0).then(|| file_system.available_space());
    #[cfg(target_os = "linux")]
    let meminfo = {
        use std::os::unix::ffi::OsStrExt;
        const TMPFS_MAGIC: u32 = 0x0102_1994;
        const RAMFS_MAGIC: u32 = 0x8584_58f6;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: `path` ends in a NUL and `stat` has room for the answer.
        if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `statfs` succeeded, so it filled `stat`.
        let kind = unsafe { stat.assume_init() }.f_type as u32;
        matches!(kind, TMPFS_MAGIC | RAMFS_MAGIC)
            .then(|| std::fs::read_to_string("/proc/meminfo").ok())
            .flatten()
    };
    #[cfg(not(target_os = "linux"))]
    let meminfo: Option<String> = None;
    least(space, meminfo.as_deref()).ok_or_else(|| io::Error::other("nothing says what is free"))
}

/// The less of `space` and the memory `meminfo`, `/proc/meminfo`'s text,
/// says is available, of those that are known.
fn least(space: Option<u64>, meminfo: Option<&str>) -> Option<Free> {
    let space = space.map(|bytes| Free {
        bytes,
        of: Resource::FileSystem,
    });
    let memory = meminfo.and_then(|text| {
        let available = text
            .lines()
            .find_map(|line| line.strip_prefix("MemAvailable:"))?;
        let kib: u64 = available.trim().strip_suffix(" kB")?.parse().ok()?;
        Some(Free {
            bytes: kib.saturating_mul(1024),
            of: Resource::Memory,
        })
    });
    space
        .into_iter()
        .chain(memory)
        .min_by_key(|free| free.bytes)
}

#[cfg(test)]
#[path = "free_space_tests.rs"]
mod tests;
