//! Memory and tasks, which systemd limits for the helper and all it starts.

use std::{
    fs,
    path::{Path, PathBuf},
};

use tokio::process::Command;

use super::{Limits, Request, HELPER};

/// The sandbox's own, in memory.
pub(super) fn scratch() -> PathBuf {
    "/tmp".into()
}

pub(super) fn clean_up(_scratch: &Path) {}

/// Starts the helper in a scope with `limits`.
pub(super) fn helper(limits: Limits) -> std::io::Result<Command> {
    let mut command = Command::new("/usr/bin/systemd-run");
    command
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg("--description=A command that Rho runs in a sandbox")
        .arg(format!("--property=MemoryMax={}", limits.memory_bytes()))
        .arg("--property=MemorySwapMax=0")
        .arg(format!("--property=TasksMax={}", limits.tasks))
        // This program, also once an upgrade replaced its file.
        .arg(format!("/proc/{}/exe", std::process::id()))
        .arg(HELPER);
    Ok(command)
}

/// `error`, by which MXC couldn't build the sandbox, for the machine's owner.
pub(super) fn explained(error: String) -> String {
    let restricted = fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    if error.contains("not permitted") && restricted.is_ok_and(|set| set.trim() == "1") {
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
        let limits = self.limits;
        (happened("memory.events", "oom_kill ").then(|| limits.memory_reached()))
            .or_else(|| happened("pids.events", "max ").then(|| limits.tasks_reached()))
    }
}
