//! Memory and tasks, which macOS can't limit for all that a command starts. So
//! the helper looks at them again and again, and one can be passed for a moment.
//! Most of this can go once MXC has limits of its own (microsoft/mxc#1498).

use std::{
    ffi::CString,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process,
    time::{Duration, Instant},
};

use tokio::process::Command;

use super::{Limits, Request, HELPER};

/// How often it looks at the processes, which took up to 8.4 ms.
const LOOK: Duration = Duration::from_millis(50);

/// A folder of the command's own, on the disk.
pub(super) fn scratch() -> PathBuf {
    // macOS names it by where its links lead.
    let folder = std::env::temp_dir();
    let folder = folder.canonicalize().unwrap_or(folder);
    folder.join(format!("rho-sandbox-{}", uuid::Uuid::new_v4()))
}

/// Deletes it whatever the command did to it. Follows no links.
pub(super) fn clean_up(scratch: &Path) {
    if scratch.exists() {
        let script = r#"chflags -RP 0 "$0"; chmod -RP u+rwx "$0"; rm -rf "$0""#;
        let mut shell = process::Command::new("/bin/sh");
        let _ = shell.args(["-c", script]).arg(scratch).output();
    }
}

/// Starts the helper behind a shell. Rho kills only that, and the helper then
/// ends the command, which would go on without it.
pub(super) fn helper(_limits: Limits) -> std::io::Result<Command> {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", r#"{ "$0" "$1" <&3 3<&- & } 3<&0; wait $!"#]);
    command.arg(std::env::current_exe()?).arg(HELPER);
    Ok(command)
}

pub(super) fn explained(error: String) -> String {
    error
}

pub(super) struct Watch {
    limits: Limits,
    scratch: PathBuf,
    looked: Instant,
}

impl Watch {
    pub(super) fn new(request: &Request) -> Result<Self, String> {
        // What the command writes is on the disk, so a file gets a limit too.
        let file = libc::rlimit {
            rlim_cur: request.limits.memory_bytes(),
            rlim_max: request.limits.memory_bytes(),
        };
        // SAFETY: `file` is a limit, and setsid has no preconditions.
        if unsafe { libc::setsid() == -1 || libc::setrlimit(libc::RLIMIT_FSIZE, &file) != 0 } {
            return Err("macOS can't limit it".into());
        }
        let scratch = request.scratch.clone();
        fs::create_dir(&scratch).map_err(|error| error.to_string())?;
        let watch = Self {
            limits: request.limits,
            scratch,
            looked: Instant::now(),
        };
        watch.used()?;
        Ok(watch)
    }

    pub(super) fn started(&self) -> Result<(), String> {
        Ok(())
    }

    /// The limit that the command is past, which has to be ended then.
    pub(super) fn passed(&mut self) -> Result<Option<String>, String> {
        if self.looked.elapsed() < LOOK {
            return Ok(None);
        }
        let (tasks, memory) = self.used()?;
        self.looked = Instant::now();
        let limits = self.limits;
        Ok(if memory > limits.memory_bytes() {
            Some(limits.memory_reached())
        } else if tasks > limits.tasks {
            Some(limits.tasks_reached())
        } else {
            None
        })
    }

    pub(super) fn reached(&self) -> Option<String> {
        None
    }

    /// How many processes the command has, and their memory.
    fn used(&self) -> Result<(u32, u64), String> {
        let mut pids = vec![0; 1 << 17];
        let room = std::mem::size_of_val(pids.as_slice()) as libc::c_int;
        // SAFETY: `pids` has as much room as it says.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), room) };
        if count <= 0 {
            return Err("macOS can't list its processes, so nothing limits them".into());
        }
        let scratch = CString::new(self.scratch.as_os_str().as_bytes()).unwrap_or_default();
        let (mut tasks, mut memory) = (0, 0);
        for pid in pids.into_iter().take(count as usize) {
            // One is the command's, whatever session or parent it gave itself,
            // if its sandbox lets it write to the command's folder.
            // SAFETY: the strings end in a zero, the filter takes a path, and
            // `used` is plain numbers, which this version of the call fills in.
            unsafe {
                if sandbox_check(pid, std::ptr::null(), 0) == 1
                    && sandbox_check(pid, c"file-write-data".as_ptr(), BY_PATH, scratch.as_ptr())
                        == 0
                {
                    let mut used: libc::rusage_info_v0 = std::mem::zeroed();
                    libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V0, (&raw mut used).cast());
                    tasks += 1;
                    memory += used.ri_phys_footprint;
                }
            }
        }
        Ok((tasks, memory))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        clean_up(&self.scratch);
    }
}

/// Without a line in the system's log for each refusal.
const BY_PATH: libc::c_int = 1 | 0x4000_0000;

extern "C" {
    // As MXC and browsers use it. Not in Apple's public headers.
    fn sandbox_check(pid: i32, what: *const libc::c_char, by: libc::c_int, ...) -> libc::c_int;
}
