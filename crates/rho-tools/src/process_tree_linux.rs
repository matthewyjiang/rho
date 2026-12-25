//! Finding what a child started, through `/proc`.

use std::fs;

use libc::pid_t;

use super::{signal, Hold};

/// A process, told by its start time from a later one with the same pid.
pub(super) struct Process {
    pid: pid_t,
    stat: Stat,
}

/// The process groups of the child `leader`, of `known` and of all below them,
/// `leader`'s first, and the processes in them.
pub(super) fn find(leader: pid_t, known: &[Process], hold: Hold) -> (Vec<pid_t>, Vec<Process>) {
    // SAFETY: these take nothing and cannot fail.
    let (host, host_group) = unsafe { (libc::getpid(), libc::getpgrp()) };
    let mut groups = vec![leader];
    hold.apply(&groups);
    // Once reaped, the child's pid can be a stranger's.
    let child = Process::read(leader).filter(|child| child.stat.parent == host);
    let left = known.iter().filter_map(|known| {
        Process::read(known.pid).filter(|now| {
            (now.stat.started, now.stat.session) == (known.stat.started, known.stat.session)
        })
    });
    let mut unread: Vec<Process> = child.into_iter().chain(left).collect();
    let mut found: Vec<Process> = Vec::new();
    while let Some(process) = unread.pop() {
        if found.iter().any(|found| found.pid == process.pid) {
            continue;
        }
        let group = process.stat.group;
        // Never this process's own group, whichever of them joined it.
        if group > 1 && group != host_group && !groups.contains(&group) {
            groups.push(group);
            hold.apply(&[group]);
        }
        unread.extend(children(process.pid).into_iter().filter(|child| {
            child.stat.parent == process.pid && child.stat.session == process.stat.session
        }));
        found.push(process);
    }
    (groups, found)
}

impl Hold {
    fn apply(self, groups: &[pid_t]) {
        match self {
            Self::Running => {}
            Self::Stopped => signal(groups, libc::SIGSTOP),
        }
    }
}

impl Process {
    fn read(pid: pid_t) -> Option<Self> {
        // The program's name comes first and need not be UTF-8.
        let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        let (_, fields) = stat.rsplit_once(") ")?;
        let mut fields = fields.split(' ').skip(1);
        let stat = Stat {
            parent: fields.next()?.parse().ok()?,
            group: fields.next()?.parse().ok()?,
            session: fields.next()?.parse().ok()?,
            started: fields.nth(15)?.parse().ok()?,
        };
        Some(Self { pid, stat })
    }
}

/// The fields of `/proc/<pid>/stat` that place a process.
struct Stat {
    parent: pid_t,
    group: pid_t,
    session: pid_t,
    /// In clock ticks since boot.
    started: u64,
}

/// The children of `pid`, which the kernel lists by the thread that started
/// them. None on a kernel built without the list.
fn children(pid: pid_t) -> Vec<Process> {
    let Ok(threads) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    threads
        .flatten()
        .filter_map(|thread| fs::read_to_string(thread.path().join("children")).ok())
        .flat_map(|children| {
            children
                .split_whitespace()
                .filter_map(|child| Process::read(child.parse().ok()?))
                .collect::<Vec<_>>()
        })
        .collect()
}
