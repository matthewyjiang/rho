//! A spawned external child process plus the process group it leads.
//!
//! External CLI agent runs spawn through here, so no path can leave a live process tree.

use std::time::Duration;

use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use super::child_termination::{prepare_child_command, ProcessTree};

/// Give the child a short grace period to exit before force-killing its process tree.
pub(crate) const TERMINATION_GRACE_PERIOD: Duration = Duration::from_millis(200);

/// Owns an external child process and its process group: dropping it kills both.
pub struct OwnedChild {
    child: Child,
    tree: ProcessTree,
}

impl OwnedChild {
    /// Spawn `command` and attach its process group.
    ///
    /// Callers map the error into their own user-facing text;
    /// [`std::io::ErrorKind::NotFound`] means the binary was not there.
    pub fn spawn(mut command: Command) -> Result<Self, std::io::Error> {
        prepare_child_command(&mut command);
        // Linux can return ETXTBSY when a just-written executable is still open
        // for write (or still being closed) under parallel test load. Retry with
        // cooperative yields only - no timed sleeps.
        let child = {
            let mut attempts = 0;
            loop {
                match command.spawn() {
                    Ok(child) => break child,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                            && attempts < 32 =>
                    {
                        attempts += 1;
                        std::thread::yield_now();
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let tree = match ProcessTree::attach(&child) {
            Ok(tree) => tree,
            Err(error) => {
                // Attach failed: best-effort kill the lone process.
                let mut child = child;
                let _ = child.start_kill();
                return Err(std::io::Error::other(error));
            }
        };
        Ok(Self { child, tree })
    }

    pub async fn terminate(&mut self) {
        let _ = self.terminate_and_wait().await;
    }

    pub(super) async fn terminate_and_wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.tree
            .terminate(&mut self.child, TERMINATION_GRACE_PERIOD)
            .await
    }

    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.child.wait().await;
        // Ensure any leftover group members are cleaned after the leader exits.
        self.tree.kill();
        status
    }

    pub fn stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub fn stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    /// Piped stderr, when the caller has no log file to redirect it into.
    pub fn stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        self.tree.kill();
        let _ = self.child.start_kill();
    }
}

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;
