//! Ending the programs a test left running on Windows, through the process
//! API: `taskkill` fails for an account signed in over SSH with a key ("The
//! user name or password is incorrect"), though it may end its own programs.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::{
        ffi::OsStringExt as _,
        io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle},
    },
    path::{Path, PathBuf},
};

use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    System::{
        ProcessStatus::K32EnumProcesses,
        Threading::{
            OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
            PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        },
    },
};

use super::{fail_teardown, poll_until, DAEMON_TEARDOWN_TIMEOUT};

/// Ends the programs that run from a file under this folder, a sandbox's, when
/// it drops: also when what comes before it, stopping the daemon, panics.
pub(crate) struct EndProgramsUnder<'a>(pub(crate) &'a Path);

impl Drop for EndProgramsUnder<'_> {
    fn drop(&mut self) {
        end_programs_under(self.0);
    }
}

/// Ends every program that runs from a file under `root`, a sandbox's
/// folder, and waits until each is gone, so `root` can be deleted and what
/// they held is free. It looks again until it finds none, as one may have
/// started another meanwhile. Other programs, a person's own rho among them,
/// are left alone: it knows the sandbox's by the folder's random name, as the
/// path to it may be spelled with short names (`RUNNER~1`) in one place and
/// without in another.
///
/// Panics, unless the thread is already panicking, if one still runs after
/// [`DAEMON_TEARDOWN_TIMEOUT`] of trying.
fn end_programs_under(root: &Path) {
    let folder = root.file_name().expect("a sandbox has a folder of its own");
    let mut left = Vec::new();
    let ended = poll_until(DAEMON_TEARDOWN_TIMEOUT, || {
        left = programs_in(folder)
            .into_iter()
            // While the handle is open, no other program can get the pid.
            .map(|(pid, program, _held)| (pid, program, end_process(pid)))
            .collect();
        left.is_empty()
    });
    if !ended {
        fail_teardown(&format!(
            "programs a test started still ran DAEMON_TEARDOWN_TIMEOUT ({DAEMON_TEARDOWN_TIMEOUT:?}) after its sandbox began to end them (pid, program, last attempt): {left:?}"
        ));
    }
}

/// How long [`end_process`] waits for a process to be gone.
const END_MILLIS: u32 = DAEMON_TEARDOWN_TIMEOUT.as_millis() as u32;

/// Ends process `pid`, and waits until it is gone. One that has exited is
/// no error.
pub fn end_process(pid: u32) -> io::Result<()> {
    let Some(process) = open(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE)? else {
        return Ok(());
    };
    // SAFETY: `process` is open with the right to terminate it.
    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
        let error = io::Error::last_os_error();
        // Refused only because it was exiting already is what was asked.
        return if exited_within(&process, END_MILLIS) {
            Ok(())
        } else {
            Err(error)
        };
    }
    if exited_within(&process, END_MILLIS) {
        Ok(())
    } else {
        Err(io::ErrorKind::TimedOut.into())
    }
}

/// The running processes whose program is in a folder called `folder`, at any
/// depth: pid, program, and the handle that keeps the pid theirs. Leaves out
/// those this user may not ask about, which no test started.
fn programs_in(folder: &OsStr) -> Vec<(u32, PathBuf, OwnedHandle)> {
    pids()
        .into_iter()
        .filter_map(|pid| {
            let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
            let process = open(pid, access).ok()??;
            let program = program(&process)?;
            let inside = program.iter().any(|part| part == folder);
            (inside && !exited_within(&process, /*millis*/ 0)).then_some((pid, program, process))
        })
        .collect()
}

/// Every process's pid.
fn pids() -> Vec<u32> {
    let mut pids = vec![0_u32; 4096];
    loop {
        let size = (pids.len() * size_of::<u32>()) as u32;
        let mut filled = 0;
        // SAFETY: `pids` holds `size` bytes, and `filled` is a u32 the call
        // writes.
        if unsafe { K32EnumProcesses(pids.as_mut_ptr(), size, &mut filled) } == 0 {
            fail_teardown(&format!(
                "could not list the running processes: {}",
                io::Error::last_os_error()
            ));
            return Vec::new();
        }
        if filled < size {
            pids.truncate(filled as usize / size_of::<u32>());
            return pids;
        }
        // A full buffer may have left some out.
        pids.resize(pids.len() * 2, 0);
    }
}

/// Opens process `pid`; `None` when no process has that pid.
fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: the call takes no pointers.
    let process = unsafe {
        OpenProcess(access, /*bInheritHandle*/ 0, pid)
    };
    if process.is_null() {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    // SAFETY: `process` is the handle `OpenProcess` just returned, owned
    // here alone.
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(process) }))
}

/// Whether `process`, open with the right to wait for it, exits within
/// `millis`.
fn exited_within(process: &OwnedHandle, millis: u32) -> bool {
    // SAFETY: `process` is open with the right to wait for it.
    unsafe { WaitForSingleObject(process.as_raw_handle(), millis) == WAIT_OBJECT_0 }
}

/// The file `process`, open with the right to ask, runs.
fn program(process: &OwnedHandle) -> Option<PathBuf> {
    // The longest path Windows names, in UTF-16 units.
    let mut name = vec![0_u16; 32_768];
    let mut length = name.len() as u32;
    // SAFETY: `name` holds `length` u16s, which the call fills and shortens
    // `length` to.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut length,
        )
    };
    (named != 0).then(|| OsString::from_wide(&name[..length as usize]).into())
}
