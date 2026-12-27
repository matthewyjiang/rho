//! Memory and tasks, which systemd limits for the helper and all it starts.

use std::{
    fs,
    path::{Path, PathBuf},
};

use tokio::process::Command;

use super::{Limits, Request};

/// A shell in a scope with `limits`.
pub(super) fn shell(limits: Limits) -> std::io::Result<Command> {
    const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";
    if !Path::new(SYSTEMD_RUN).exists() {
        let why = format!("the sandbox needs {SYSTEMD_RUN}, which is part of systemd");
        return Err(std::io::Error::other(why));
    }
    let mut command = Command::new(SYSTEMD_RUN);
    command
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg("--description=A command that Rho runs in a sandbox")
        .arg(format!("--property=MemoryMax={}", limits.memory_bytes()))
        .arg("--property=MemorySwapMax=0")
        .arg(format!("--property=TasksMax={}", limits.tasks))
        // Should the helper not end it.
        .arg(format!(
            "--property=RuntimeMaxSec={}",
            limits.time.as_secs() + 10
        ))
        .arg("/bin/sh");
    Ok(command)
}

/// `error`, by which MXC couldn't build the sandbox, for the machine's owner.
pub(super) fn explained(error: String) -> String {
    let restricted = fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    // Later versions have the profile that lets it, and the error doesn't tell.
    if restricted.is_ok_and(|set| set.trim() == "1")
        && Path::new("/usr/bin/bwrap").exists()
        && !Path::new("/etc/apparmor.d/bwrap-userns-restrict").exists()
    {
        "Ubuntu keeps bubblewrap from building the sandbox here, and \
         https://matthewyjiang.github.io/rho/bot#ubuntu-2404 says how its owner can allow it"
            .into()
    } else {
        error
    }
}

/// Which process Linux ends first once the memory ran out: the one with the
/// highest score. All that this process starts gets the score it has then.
const SCORE: &str = "/proc/self/oom_score_adj";

pub(super) struct Watch {
    limits: Limits,
    /// The command's own folder, in memory.
    pub(super) scratch: PathBuf,
    group: PathBuf,
    score: String,
}

impl Watch {
    /// systemd takes a limit it can't enforce without a word, so this looks at
    /// the control group itself.
    pub(super) fn new(request: &Request) -> Result<Self, String> {
        let limits = request.limits;
        let own = fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let own = own.lines().find_map(|line| line.strip_prefix("0::/"));
        let group = Path::new("/sys/fs/cgroup").join(own.unwrap_or_default());
        let is = |file: &str, limit: u64| {
            fs::read_to_string(group.join(file)).is_ok_and(|set| set.trim() == limit.to_string())
        };
        if !is("memory.max", limits.memory_bytes()) || !is("pids.max", limits.tasks.into()) {
            return Err("systemd can't limit its memory and tasks here".into());
        }
        let score = fs::read_to_string(SCORE).map_err(|error| error.to_string())?;
        fs::write(SCORE, "1000").map_err(|error| error.to_string())?;
        Ok(Self {
            limits,
            scratch: "/tmp".into(),
            group,
            score,
        })
    }

    /// Has the command end before this process, which has to say why.
    pub(super) fn started(&self) -> Result<(), String> {
        fs::write(SCORE, &self.score).map_err(|error| error.to_string())
    }

    /// The kernel holds the limits, so there is nothing to look at meanwhile.
    pub(super) fn passed(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// The limit that the command reached, once it ended.
    pub(super) fn reached(&self) -> Option<String> {
        let happened = |file: &str, name: &str| {
            let counts = fs::read_to_string(self.group.join(file)).unwrap_or_default();
            let mut counts = counts.lines().filter_map(|line| line.strip_prefix(name));
            counts.any(|count| count != "0")
        };
        let Limits {
            memory_mib, tasks, ..
        } = self.limits;
        if happened("memory.events", "oom_kill ") {
            Some(format!(
                "{memory_mib} MiB of memory, with the files it wrote"
            ))
        } else if happened("pids.events", "max ") {
            Some(format!("{tasks} processes and threads at once"))
        } else {
            None
        }
    }
}
