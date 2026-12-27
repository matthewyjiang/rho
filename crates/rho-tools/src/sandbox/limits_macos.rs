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

use super::{Limits, Request};

/// How often it looks at the processes, which took up to 8.4 ms.
const LOOK: Duration = Duration::from_millis(50);

pub(super) fn shell(_limits: Limits) -> std::io::Result<Command> {
    Ok(Command::new("/bin/sh"))
}

/// The helper says all there is to say.
pub(super) fn at_end(_limits: Limits) -> &'static str {
    ""
}

pub(super) fn explained(error: String) -> String {
    error
}

pub(super) struct Watch {
    limits: Limits,
    /// The command's own folder, on the disk.
    pub(super) scratch: PathBuf,
    looked: Instant,
}

impl Watch {
    pub(super) fn new(request: &Request) -> Result<Self, String> {
        // What the command writes is on the disk, so a file gets a limit too.
        let file = libc::rlimit {
            rlim_cur: request.limits.memory_bytes(),
            rlim_max: request.limits.memory_bytes(),
        };
        // The command gets this too: at the limit its programs then say that the
        // file is too large, rather than end without a word.
        // SAFETY: `file` is a limit, and nothing here handles the signal.
        if unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            libc::setrlimit(libc::RLIMIT_FSIZE, &file) != 0
        } {
            return Err("macOS can't limit it".into());
        }
        // macOS names it by where its links lead.
        let folder = std::env::temp_dir().canonicalize();
        let folder = folder.map_err(|error| error.to_string())?;
        let scratch = folder.join(format!("rho-sandbox-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&scratch).map_err(|error| error.to_string())?;
        let watch = Self {
            limits: request.limits,
            scratch,
            looked: Instant::now(),
        };
        watch.used()?;
        Ok(watch)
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
            Some(format!("{} MiB of memory", limits.memory_mib))
        } else if tasks > limits.tasks {
            Some(format!("{} processes at once", limits.tasks))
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
        let path = |path: &Path| CString::new(path.as_os_str().as_bytes()).unwrap_or_default();
        let scratch = path(&self.scratch);
        let around = path(self.scratch.parent().unwrap_or(&self.scratch));
        let (mut tasks, mut memory) = (0, 0);
        for pid in pids.into_iter().take(count as usize) {
            // One is the command's, whatever session or parent it gave itself,
            // if its sandbox lets it write to the command's folder and not to
            // the one around that, as other programs' sandboxes may. Both exist:
            // of a path that doesn't, the answer is no.
            // SAFETY: the strings end in a zero, the filter takes a path, and
            // `used` is plain numbers, which this version of the call fills in.
            unsafe {
                let may_write = |path: &CString| {
                    sandbox_check(pid, c"file-write-data".as_ptr(), BY_PATH, path.as_ptr()) == 0
                };
                let is_sandboxed =
                    sandbox_check(pid, /*what*/ std::ptr::null(), /*by*/ 0) == 1;
                if is_sandboxed && may_write(&scratch) && !may_write(&around) {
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
    /// Deletes the folder whatever the command did to it. Follows no links.
    fn drop(&mut self) {
        let script = r#"chflags -RP 0 "$0"; chmod -RP u+rwx "$0"; rm -rf "$0""#;
        let mut shell = process::Command::new("/bin/sh");
        let _ = shell.args(["-c", script]).arg(&self.scratch).output();
    }
}

/// Without a line in the system's log for each refusal.
const BY_PATH: libc::c_int = 1 | 0x4000_0000;

extern "C" {
    // As MXC and browsers use it. Not in Apple's public headers.
    fn sandbox_check(pid: i32, what: *const libc::c_char, by: libc::c_int, ...) -> libc::c_int;
}
