use std::{io, process::ExitStatus, time::Duration};

use tokio::process::{Child, Command};

/// Isolate the child before it can execute or create descendants.
pub(crate) fn prepare_child_command(command: &mut Command) {
    #[cfg(unix)]
    rho_tools::process_session::start_new_session(command.as_std_mut());
    #[cfg(windows)]
    rho_tools::process_supervision::WindowsJob::prepare(command);
}

#[cfg(unix)]
pub(crate) struct ProcessTree(i32);
#[cfg(unix)]
impl ProcessTree {
    pub(crate) fn attach(child: &Child) -> Result<Self, String> {
        child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .map(Self)
            .ok_or_else(|| "spawned process has no pid".into())
    }
    /// The tree of a shell command that a call hands over while it runs.
    pub(crate) fn of_long_command(child: &Child) -> Self {
        Self::attach(child).expect("a command that runs has a pid")
    }
    fn signal(&self, signal: i32) {
        unsafe {
            libc::kill(-self.0, signal);
        }
    }
    /// Ends the tree, giving `child` `grace` to exit on its own first.
    /// Returns how `child` ended.
    pub(crate) async fn terminate(
        &self,
        child: &mut Child,
        grace: Duration,
    ) -> io::Result<ExitStatus> {
        self.signal(libc::SIGTERM);
        let exited = tokio::time::timeout(grace, child.wait()).await;
        // Also after an exit: the group leader can exit while descendants
        // still own output pipes.
        self.signal(libc::SIGKILL);
        match exited {
            Ok(status) => status,
            Err(_) => child.wait().await,
        }
    }
    pub(crate) fn kill(&self) {
        self.signal(libc::SIGKILL);
    }
}

#[cfg(windows)]
pub(crate) struct ProcessTree(rho_tools::process_supervision::WindowsJob);
#[cfg(windows)]
impl ProcessTree {
    pub(crate) fn attach(child: &Child) -> Result<Self, String> {
        rho_tools::process_supervision::WindowsJob::attach(child)
            .map(Self)
            .map_err(|error| error.to_string())
    }
    /// The tree of a shell command that a call hands over while it runs.
    pub(crate) fn of_long_command(
        _child: &Child,
        job: rho_tools::process_supervision::WindowsJob,
    ) -> Self {
        Self(job)
    }
    // Windows terminates the job immediately; unlike Unix, there is no SIGTERM
    // grace period for these console-independent child processes.
    pub(crate) async fn terminate(
        &self,
        child: &mut Child,
        _grace: Duration,
    ) -> io::Result<ExitStatus> {
        self.kill();
        child.wait().await
    }
    pub(crate) fn kill(&self) {
        self.0.kill();
    }
}
