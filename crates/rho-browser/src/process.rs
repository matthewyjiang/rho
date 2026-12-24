//! Watches the browser process: its exit closes the connection, and dropping
//! the watcher's handle kills it.

use crate::connection::{Closer, PipeEnd};
use crate::CloseReason;
use std::process::ExitStatus;
use std::time::Duration;
use tokio::process::Child;
use tokio::sync::{oneshot, watch};

/// How long a browser that closed its end of the pipe may take to exit before
/// it is killed. Chrome exits when its pipe closes: chrome-headless-shell 158
/// exited 36 ms after `Browser.close` on Linux and 45-199 ms after it on
/// GitHub's `windows-latest`, and 248-521 ms after its launcher was killed
/// there. This waits ten times the slowest of those.
pub(crate) const EXIT_GRACE: Duration = Duration::from_secs(5);

/// The running browser process. Dropping it kills the process.
pub(crate) struct Process {
    pid: Option<u32>,
    exit: watch::Receiver<Option<ExitStatus>>,
    /// Dropping it kills the browser.
    kill: Option<oneshot::Sender<()>>,
}

impl Process {
    /// Takes over `child`. When it exits, for any reason, `closer` closes the
    /// connection with its exit status, so waiting calls fail at once instead
    /// of hanging on a pipe another process may still hold open. When the
    /// pipe ends first, the browser gets [`EXIT_GRACE`] to exit on its own
    /// before it is killed.
    pub(crate) fn watch(mut child: Child, closer: Closer, mut pipe_end: PipeEnd) -> Self {
        let pid = child.id();
        let (exit_sender, exit) = watch::channel(None);
        let (kill_sender, mut killed) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                _ = &mut killed => kill_and_wait(&mut child).await,
                // Borrowed, so it lives until the exit has closed the
                // connection: a pipe that ends just after the exit would
                // find it gone and close the connection as broken first.
                // A kill still cuts the grace short.
                _ = &mut pipe_end.0 => tokio::select! {
                    status = child.wait() => status,
                    _ = &mut killed => kill_and_wait(&mut child).await,
                    () = tokio::time::sleep(EXIT_GRACE) => kill_and_wait(&mut child).await,
                },
            };
            match status {
                Ok(status) => {
                    closer.close(CloseReason::Exited(status));
                    exit_sender.send_replace(Some(status));
                }
                // Dropping `exit_sender` tells waiters the status is unknown.
                Err(error) => closer.close(CloseReason::Io(error.to_string().into())),
            }
        });
        Self {
            pid,
            exit,
            kill: Some(kill_sender),
        }
    }

    /// Kills the process; [`Process::exited`] reports when it is gone.
    pub(crate) fn kill(&mut self) {
        self.kill = None;
    }

    /// The process id, until the process is known to have exited, after
    /// which the id may belong to another process.
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid.filter(|_| self.exit.borrow().is_none())
    }

    /// Waits for the process to exit. `None` means its status could not be
    /// read.
    pub(crate) async fn exited(&self) -> Option<ExitStatus> {
        let mut exit = self.exit.clone();
        exit.wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|status| *status)
    }
}

async fn kill_and_wait(child: &mut Child) -> std::io::Result<ExitStatus> {
    // An error here means the process already exited, which the wait reports.
    let _ = child.start_kill();
    child.wait().await
}

#[cfg(all(test, unix))]
#[path = "process_tests.rs"]
mod tests;
