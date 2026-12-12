//! Temporary diagnostics for the macOS daemon teardown dispatch. Only kernel
//! counters and process identity; never read arguments, environment or logs.

use std::{
    io,
    mem::{size_of, MaybeUninit},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr,
    time::{Duration, Instant},
};

pub(super) struct Trace {
    profile: Option<std::fs::File>,
    start: Instant,
    queue: io::Result<OwnedFd>,
    exit: Option<Duration>,
    samples: Vec<String>,
}

impl Trace {
    pub(super) fn new(pid: u32) -> Self {
        let mut trace = Self {
            profile: None,
            start: Instant::now(),
            queue: subscribe(pid),
            exit: None,
            samples: Vec::new(),
        };
        trace.sample(pid, "before signal");
        trace
    }

    pub(super) fn arm(&mut self, home: &crate::env::IsolatedHome) {
        if std::thread::current().name()
            == Some("mcp::answer::an_mcp_host_answers_a_persons_sessions_question")
        {
            self.profile = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(home.path().join("mcp-shutdown-profile"))
                .ok();
        }
    }

    pub(super) fn sample(&mut self, pid: u32, phase: &str) {
        let at = self.start.elapsed();
        if let (None, Ok(queue)) = (self.exit, &self.queue) {
            match exit_ready(queue) {
                Ok(true) => self.exit = Some(self.start.elapsed()),
                Ok(false) => {}
                Err(error) => self.samples.push(format!("{at:?} kevent: {error}")),
            }
        }
        self.samples.push(format!("{at:?} {phase}: {}", state(pid)));
    }

    pub(super) fn report(&self) {
        if let Some(file) = &self.profile {
            use std::io::Read;
            let mut reader = file;
            let mut text = String::new();
            let _ = reader.read_to_string(&mut text);
            for line in text.lines().filter(|line| {
                line.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" _.$:=-".contains(&b))
            }) {
                eprintln!("MCP_DIAG profile {line}");
            }
        }
        if self.profile.is_some() {
            for sample in &self.samples {
                let Some((at, _)) = sample.split_once(' ') else {
                    continue;
                };
                let counters: Vec<_> = sample
                    .split_ascii_whitespace()
                    .filter(|part| {
                        part.split_once('=').is_some_and(|(name, value)| {
                            matches!(name, "threads" | "running" | "user" | "system" | "switches")
                                && value.parse::<u64>().is_ok()
                        })
                    })
                    .collect();
                if !counters.is_empty() {
                    eprintln!("MCP_DIAG cpu {at} {}", counters.join(" "));
                }
            }
            eprintln!(
                "MCP_DIAG observer elapsed={:?} registered={} first_exit={:?}",
                self.start.elapsed(),
                self.queue.is_ok(),
                self.exit
            );
        }
        eprintln!(
            "test_pid={} elapsed={:?} subscription_error={:?} first_NOTE_EXIT={:?} samples={:?}",
            std::process::id(),
            self.start.elapsed(),
            self.queue.as_ref().err(),
            self.exit,
            self.samples,
        );
    }
}

fn subscribe(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: kqueue returns a new descriptor on success.
    let fd = unsafe { libc::kqueue() };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the freshly created descriptor has no other owner.
    let queue = unsafe { OwnedFd::from_raw_fd(fd) };
    let add = libc::kevent {
        ident: pid as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: ptr::null_mut(),
    };
    // SAFETY: one valid input, no output requested; registration never waits for events.
    if unsafe { libc::kevent(fd, &add, 1, ptr::null_mut(), 0, ptr::null()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(queue)
}

fn exit_ready(queue: &OwnedFd) -> io::Result<bool> {
    let mut event = MaybeUninit::<libc::kevent>::uninit();
    let now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: space for one event, no changes, zero timeout. Read only on delivery.
    match unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            ptr::null(),
            0,
            event.as_mut_ptr(),
            1,
            &now,
        )
    } {
        0 => Ok(false),
        1 => {
            // SAFETY: the kernel filled one event.
            let event = unsafe { event.assume_init() };
            Ok(event.fflags & libc::NOTE_EXIT != 0)
        }
        _ => Err(io::Error::last_os_error()),
    }
}

fn state(pid: u32) -> String {
    let mut info = MaybeUninit::<libc::proc_taskallinfo>::uninit();
    let size = size_of::<libc::proc_taskallinfo>() as i32;
    // SAFETY: the output buffer matches the requested flavor and byte count.
    let read = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTASKALLINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return format!("proc_pidinfo={read}: {}", io::Error::last_os_error());
    }
    // SAFETY: the kernel returned the full structure.
    let info = unsafe { info.assume_init() };
    let b = info.pbsd;
    let t = info.ptinfo;
    format!(
        "pid={} ppid={} birth={}.{} state={} flags={:#x} threads={} running={} user={} system={} switches={}",
        b.pbi_pid, b.pbi_ppid, b.pbi_start_tvsec, b.pbi_start_tvusec, b.pbi_status, b.pbi_flags,
        t.pti_threadnum, t.pti_numrunning, t.pti_total_user, t.pti_total_system, t.pti_csw,
    )
}

#[cfg(test)]
#[path = "observe_tests.rs"]
mod tests;
