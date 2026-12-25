use crate::cdp::browser::{Close, GetVersion, Version};
use crate::process::{Process, EXIT_GRACE};
use crate::{pipe, CdpError, Connection, LaunchError};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::process::Command;

/// How to start a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    /// chrome-headless-shell, or a full Chrome with `--headless` in
    /// [`LaunchOptions::extra_args`].
    pub executable: PathBuf,
    /// The profile directory. The caller creates a fresh one and removes it
    /// once [`Browser::close`] returns, since a dropped browser may still be
    /// exiting. It must never be the user's real profile.
    pub user_data_dir: PathBuf,
    pub sandbox: Sandbox,
    /// Switches added after rho's own.
    pub extra_args: Vec<String>,
    /// How long the browser may take to answer its first CDP call. The
    /// default, 30 s, is a tripwire for a hung start: chrome-headless-shell
    /// 158 answers within 120 ms on Linux with a cold disk cache, and a cold
    /// first start on GitHub's `windows-latest` loaded its first page in
    /// 1.26 s.
    pub handshake_timeout: Duration,
}

impl LaunchOptions {
    pub fn new(executable: impl Into<PathBuf>, user_data_dir: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            user_data_dir: user_data_dir.into(),
            sandbox: Sandbox::Enabled,
            extra_args: Vec::new(),
            handshake_timeout: Duration::from_secs(30),
        }
    }

    fn switches(&self) -> Vec<OsString> {
        // Built as an OsString so a profile path that is not UTF-8 reaches
        // the browser unchanged.
        let mut user_data_dir = OsString::from("--user-data-dir=");
        user_data_dir.push(&self.user_data_dir);
        let mut switches = vec![
            OsString::from("--remote-debugging-pipe"),
            user_data_dir,
            // Only a full Chrome has a first run and a default-browser check.
            OsString::from("--no-first-run"),
            OsString::from("--no-default-browser-check"),
            // Site isolation, which desktop Chrome has on and
            // chrome-headless-shell only with this: a frame from another site
            // gets a process of its own, so one that breaks into its process
            // finds none of the page around it there.
            OsString::from("--site-per-process"),
        ];
        match self.sandbox {
            Sandbox::Enabled => {}
            Sandbox::Disabled => switches.push(OsString::from("--no-sandbox")),
        }
        switches.extend(self.extra_args.iter().map(OsString::from));
        switches
    }
}

/// Whether the browser runs its renderers in Chrome's sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sandbox {
    Enabled,
    /// `--no-sandbox`: for hosts where the sandbox cannot start, such as
    /// Linux with unprivileged user namespaces restricted. A page that
    /// exploits the renderer then runs with the daemon's rights.
    Disabled,
}

/// A running browser and its connection. Dropping it kills the browser.
pub struct Browser {
    connection: Connection,
    version: Version,
    process: Process,
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("version", &self.version)
            .field("pid", &self.pid())
            .finish_non_exhaustive()
    }
}

impl Browser {
    /// Starts the browser and returns once it answers `Browser.getVersion`.
    pub async fn launch(options: &LaunchOptions) -> Result<Self, LaunchError> {
        let (ours, theirs) = pipe::create().map_err(LaunchError::Pipe)?;
        let mut command = Command::new(&options.executable);
        command
            .args(options.switches())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = theirs
            .spawn(&mut command)
            .map_err(|source| LaunchError::Spawn {
                executable: options.executable.clone(),
                source,
            })?;
        let (connection, pipe_end) = Connection::spawn_watched(ours.from_browser, ours.to_browser)
            .map_err(LaunchError::Pipe)?;
        let mut process = Process::watch(child, connection.closer(), pipe_end);
        let limit = options.handshake_timeout;
        let handshake = tokio::time::timeout(limit, connection.call(&GetVersion {})).await;
        let error = match handshake {
            Ok(Ok(version)) => {
                return Ok(Self {
                    connection,
                    version,
                    process,
                })
            }
            Err(_) => LaunchError::HandshakeTimeout { limit },
            // The browser died before it answered. Its exit status says why,
            // such as a sandbox that cannot start, and the pipe may have
            // reported the end first.
            Ok(Err(error @ CdpError::Closed { .. })) => {
                match tokio::time::timeout(limit, process.exited()).await {
                    Ok(Some(status)) => return Err(LaunchError::Exited { status }),
                    Ok(None) | Err(_) => LaunchError::Handshake(error),
                }
            }
            Ok(Err(error)) => LaunchError::Handshake(error),
        };
        // A browser that started but never answered is killed and waited
        // for, so the caller can remove its profile once this returns.
        process.kill();
        process.exited().await;
        Err(error)
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// What `Browser.getVersion` answered at launch.
    pub fn version(&self) -> &Version {
        &self.version
    }

    /// The browser process's id, until it is known to have exited.
    pub fn pid(&self) -> Option<u32> {
        self.process.pid()
    }

    /// Waits for the browser to exit, such as after a crash. `None` means its
    /// exit status could not be read.
    pub async fn exited(&self) -> Option<ExitStatus> {
        self.process.exited().await
    }

    /// Closes the browser with `Browser.close`, and kills it if it has not
    /// exited within 5 s.
    pub async fn close(mut self) -> Option<ExitStatus> {
        let graceful = async {
            // The browser may close the pipe before it answers, so the answer
            // tells nothing; its exit does.
            let _ = self.connection.call(&Close {}).await;
            self.process.exited().await
        };
        if let Ok(status) = tokio::time::timeout(EXIT_GRACE, graceful).await {
            return status;
        }
        self.process.kill();
        self.process.exited().await
    }
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
