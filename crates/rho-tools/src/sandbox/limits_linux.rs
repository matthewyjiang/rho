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

/// What the shell runs once the helper ended: says whether the memory ran out.
/// Linux may have ended the helper for it, as files in memory are no process's
/// own, but not the shell, which is smaller. It starts no process, which might
/// not fit.
pub(super) fn at_end(limits: Limits) -> String {
    format!(
        r#"code=$?
IFS=: read -r _ _ group </proc/self/cgroup
events=/sys/fs/cgroup$group/memory.events
[ ! -r "$events" ] || while read -r event count; do
    if [ "$event" = oom_kill ] && [ "$count" != 0 ]; then
        echo "Limit reached: {} MiB of memory, with the files it wrote." >&2
        code=1
    fi
done <"$events"
exit "$code""#,
        limits.memory_mib
    )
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

pub(super) struct Watch {
    limits: Limits,
    /// The command's own folder, in memory.
    pub(super) scratch: PathBuf,
    group: PathBuf,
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
        Ok(Self {
            limits,
            scratch: "/tmp".into(),
            group,
        })
    }

    /// The kernel holds the limits, so there is nothing to look at meanwhile.
    pub(super) fn passed(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// The limit that the command reached, once it ended. [`at_end`] has that of
    /// the memory.
    pub(super) fn reached(&self) -> Option<String> {
        let happened = |file: &str, name: &str| {
            let counts = fs::read_to_string(self.group.join(file)).unwrap_or_default();
            let mut counts = counts.lines().filter_map(|line| line.strip_prefix(name));
            counts.any(|count| count != "0")
        };
        let tasks = self.limits.tasks;
        happened("pids.events", "max ").then(|| format!("{tasks} processes and threads at once"))
    }
}
