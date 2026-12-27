//! Memory and processes, which a job holds for the helper and all it starts.
//! Windows ends the job, and with it the command, when the helper ends.

use std::{
    fs, io,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW,
            JobObjectAssociateCompletionPortInformation, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_ASSOCIATE_COMPLETION_PORT,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
            JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        },
        SystemServices::{JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT, JOB_OBJECT_MSG_JOB_MEMORY_LIMIT},
        Threading::{GetCurrentProcess, CREATE_NO_WINDOW},
        IO::{CreateIoCompletionPort, GetQueuedCompletionStatus},
    },
};

use super::{helper::say, Limits, Request};
use crate::{process_supervision::WindowsJob, shell_process::ProcessSupervisor, tool::ToolError};

/// Rho's hold on the helper: none. In a job of Rho's the helper would end with
/// Rho, before it could delete the command's folder.
pub(super) struct Guard;

impl ProcessSupervisor for Guard {
    fn prepare(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    fn attach(_helper: &Child) -> Result<Self, ToolError> {
        Ok(Self)
    }

    fn kill(&mut self) {}

    fn let_go(self) -> WindowsJob {
        unreachable!("a command of the sandbox never goes on in the background")
    }
}

pub(super) fn explained(error: String) -> String {
    format!("Windows can't build the sandbox here: {error}")
}

pub(super) struct Watch {
    limits: Limits,
    /// The command's own folder, on the disk.
    pub(super) scratch: PathBuf,
    /// Where Windows says that the command is at a limit.
    port: HANDLE,
}

impl Watch {
    pub(super) fn new(request: &Request) -> Result<Self, String> {
        let port = hold(request.limits)
            .map_err(|error| format!("Windows can't limit its memory and processes: {error}"))?;
        let scratch = folders()
            .ok_or("Your home folder isn't known")?
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&scratch).map_err(|error| error.to_string())?;
        Ok(Self {
            limits: request.limits,
            scratch,
            port,
        })
    }

    /// The limit that the command is at, which has to be ended then.
    pub(super) fn passed(&mut self) -> Result<Option<String>, String> {
        Ok(self.reached())
    }

    pub(super) fn reached(&self) -> Option<String> {
        loop {
            let (mut what, mut job, mut process) = (0, 0, std::ptr::null_mut());
            // SAFETY: the port is open as long as this process, and the rest
            // are places for what it says.
            let said = unsafe {
                GetQueuedCompletionStatus(
                    self.port,
                    &mut what,
                    &mut job,
                    &mut process,
                    /*dwmilliseconds*/ 0,
                )
            };
            match what {
                _ if said == 0 => return None,
                JOB_OBJECT_MSG_JOB_MEMORY_LIMIT => {
                    return Some(format!("{} MiB of memory", self.limits.memory_mib))
                }
                JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT => {
                    return Some(format!("{} processes at once", self.limits.tasks))
                }
                // A process started or ended.
                _ => {}
            }
        }
    }
}

impl Drop for Watch {
    /// Deletes the command's folder, following no links. Windows may take a
    /// moment to let go of it after the command ended.
    fn drop(&mut self) {
        let end = Instant::now() + Duration::from_secs(5);
        while fs::remove_dir_all(&self.scratch).is_err() && self.scratch.exists() {
            if Instant::now() > end {
                say(format_args!(
                    "Its folder stayed: {}.",
                    self.scratch.display()
                ));
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Where the commands' folders are. Not with the temporary files: there Git
/// can't write in the sandbox (microsoft/mxc#1676).
pub(super) fn folders() -> Option<PathBuf> {
    let set = std::env::var_os("RHO_HOME").filter(|set| !set.is_empty());
    let rho = set.map(PathBuf::from);
    let rho = rho.or_else(|| Some(crate::paths::home_dir()?.join(".rho")))?;
    Some(std::path::absolute(rho).ok()?.join("sandbox"))
}

/// Puts this process in a job with `limits`, whose port it returns. Both stay
/// open until this process ends.
fn hold(limits: Limits) -> io::Result<HANDLE> {
    let mut held = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    held.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    held.BasicLimitInformation.ActiveProcessLimit = limits.tasks;
    held.JobMemoryLimit = usize::try_from(limits.memory_bytes()).unwrap_or(usize::MAX);
    // SAFETY: both structs are what the call for them takes, with their size.
    unsafe {
        let port = CreateIoCompletionPort(INVALID_HANDLE_VALUE, std::ptr::null_mut(), 0, 1);
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let told = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: std::ptr::null_mut(),
            CompletionPort: port,
        };
        if port.is_null()
            || job.is_null()
            || SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const held).cast(),
                size_of_val(&held) as u32,
            ) == 0
            || SetInformationJobObject(
                job,
                JobObjectAssociateCompletionPortInformation,
                (&raw const told).cast(),
                size_of_val(&told) as u32,
            ) == 0
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(port)
    }
}
