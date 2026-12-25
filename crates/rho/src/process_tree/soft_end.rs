//! Running a command that is asked to end before it is killed, as git must
//! be: killed outright, it leaves its `.lock` files in the repository, and
//! every later git command there fails on them.
//!
//! Windows can only kill a tree of processes that has no console.

use std::{
    future::Future,
    io,
    pin::pin,
    process::{Output, Stdio},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt as _},
    process::Command,
    time::Instant,
};

use super::{ProcessTree, SupervisedTree};

/// How long processes have to end once asked to, before they are killed, and
/// then once killed, before nobody waits for them any more.
///
/// Receipt: `git worktree add` of 100,000 files, asked to end halfway, first
/// removes what it checked out: 0.75 s at most over 9 runs, on a busy 24-core
/// Linux machine with git 2.56.1. Killed ones end in milliseconds. This also
/// leaves half of the 4 s a daemon's stop has (`DRAIN_TIMEOUT`) when a hook
/// ignores being asked.
const END_WITHIN: Duration = Duration::from_secs(2);

/// How often processes are looked for meanwhile. On Linux a look reads
/// `/proc`: 9 ms for 760 processes, in a script.
const LOOK_EVERY: Duration = Duration::from_millis(25);

/// What becomes of the processes a command started and left running, once it
/// ended by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeftRunning {
    #[cfg(unix)]
    Stays,
    Ends,
}

/// Runs `command` to its end with its output piped, in a process tree of its
/// own, unless `cut` resolves first: then the tree is ended and `None`
/// returned, once nothing of it runs. Dropping the future asks the tree to
/// end, and kills what then stays if the runtime lives on.
pub(crate) async fn output_until(
    command: &mut Command,
    left_running: LeftRunning,
    cut: impl Future<Output = ()>,
) -> io::Result<Option<Output>> {
    SupervisedTree::prepare(command);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut tree = SoftTree::attach(&child)?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let mut run = pin!(async { tokio::try_join!(read(stdout), read(stderr), child.wait()) });
    let ended = tokio::select! {
        biased;
        () = cut => None,
        ended = &mut run => Some(ended?),
    };
    let Some((stdout, stderr, status)) = ended else {
        // Still read and waited for: a hook that cleans up may say so, and
        // would else end on its closed output instead.
        let run = async {
            let _ = run.await;
            std::future::pending().await
        };
        tokio::select! {
            () = tree.end() => {}
            () = run => {}
        }
        return Ok(None);
    };
    match left_running {
        #[cfg(unix)]
        LeftRunning::Stays => tree.release(),
        LeftRunning::Ends => tree.kill(),
    }
    Ok(Some(Output {
        status,
        stdout,
        stderr,
    }))
}

/// Waits until nothing `runs`, [`END_WITHIN`] at most. Whether it came to that.
async fn ended<F: Future<Output = bool>>(runs: impl Fn() -> F) -> bool {
    let deadline = Instant::now() + END_WITHIN;
    while runs().await {
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
    true
}

async fn read(pipe: Option<impl AsyncRead + Unpin>) -> io::Result<Vec<u8>> {
    let mut read = Vec::new();
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(&mut read).await?;
    }
    Ok(read)
}

#[cfg(unix)]
use unix::SoftTree;

#[cfg(unix)]
mod unix {
    use std::io;

    use super::{
        super::{kill_group, signal_group},
        ended, END_WITHIN,
    };

    /// The process group a child leads, `None` once it is let go.
    pub(super) struct SoftTree(Option<u32>);

    impl SoftTree {
        pub(super) fn attach(child: &tokio::process::Child) -> io::Result<Self> {
            Ok(Self(child.id()))
        }

        /// Ends all in the group and waits until it did.
        pub(super) async fn end(&mut self) {
            end(self.0).await;
            self.0 = None;
        }

        pub(super) fn kill(mut self) {
            kill_group(self.0.take());
        }

        pub(super) fn release(mut self) {
            self.0 = None;
        }
    }

    impl Drop for SoftTree {
        fn drop(&mut self) {
            let Some(group) = self.0.take() else { return };
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => {
                    // At once, as the runtime may be ending too.
                    signal_group(Some(group), libc::SIGTERM);
                    runtime.spawn(end(Some(group)));
                }
                Err(_) => kill_group(Some(group)),
            }
        }
    }

    /// Whether any process of the group `leader` leads still runs. One that ended
    /// but was not waited for doesn't, though a signal finds it: the PID 1 of a
    /// container may never wait for the orphans it gets. Reads `/proc` on Linux,
    /// so call it off the async workers.
    pub(super) fn group_runs(leader: Option<u32>) -> bool {
        if !signal_group(leader, 0) {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let (Some(leader), Ok(processes)) = (leader, std::fs::read_dir("/proc")) {
            let mut members = processes.flatten().filter_map(|process| {
                // Its state, its parent and its group follow its name.
                let stat = std::fs::read_to_string(process.path().join("stat")).ok()?;
                let mut fields = stat.rsplit_once(") ")?.1.split(' ');
                let (state, group) = (fields.next()?, fields.nth(1)?);
                (group.parse() == Ok(leader)).then_some(matches!(state, "Z" | "X"))
            });
            // None at all, though the signal found some: this `/proc` is of other
            // processes.
            let Some(ended) = members.next() else {
                return true;
            };
            return !(ended && members.all(|ended| ended));
        }
        true
    }

    async fn end(group: Option<u32>) {
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            signal_group(group, signal);
            let runs = || async move {
                let runs = tokio::task::spawn_blocking(move || group_runs(group));
                runs.await.unwrap_or(true)
            };
            if ended(runs).await {
                return;
            }
            tracing::warn!(
                ?group,
                signal,
                "processes did not end within END_WITHIN ({END_WITHIN:?}) of a signal"
            );
        }
    }
}

#[cfg(windows)]
use windows::SoftTree;

#[cfg(windows)]
mod windows {
    use std::io;

    use rho_tools::process_supervision::WindowsJob;

    use super::{ended, END_WITHIN};

    /// The job a child and all it started are in.
    pub(super) struct SoftTree(WindowsJob);

    impl SoftTree {
        pub(super) fn attach(child: &tokio::process::Child) -> io::Result<Self> {
            WindowsJob::attach(child).map(Self)
        }

        /// Kills all in the job and waits until it ended.
        pub(super) async fn end(&mut self) {
            self.0.kill();
            let runs = || async { self.0.active_processes().is_ok_and(|active| active > 0) };
            if !ended(runs).await {
                tracing::warn!(
                    "processes did not end within END_WITHIN ({END_WITHIN:?}) of being killed"
                );
            }
        }

        pub(super) fn kill(self) {
            self.0.kill();
        }
    }
}

#[cfg(all(test, unix))]
#[path = "soft_end_tests.rs"]
mod tests;
