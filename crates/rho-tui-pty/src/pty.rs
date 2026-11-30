//! Low-level PTY controller: spawn, inject, resize, drain, and cleanup.
//!
//! The implementation lives in `rho-coding-agent` so the published crate can
//! drive Claude `/usage`. This crate compiles that file by path instead of
//! depending on `rho-coding-agent`: a package edge here would cycle with the
//! app's `rho-tui-pty` dev-dependency, and release-please's cargo-workspace
//! plugin fails closed on that graph.

#[path = "../../rho/src/pty.rs"]
mod shared;

#[cfg(test)]
use shared::QueryWatch;
pub use shared::{PtySize, QueryReply};

#[cfg(test)]
#[path = "pty_tests.rs"]
mod tests;

#[cfg(any(unix, windows))]
pub use shared::PtyController;

#[cfg(not(any(unix, windows)))]
mod unsupported {
    use std::{path::Path, time::Duration};

    use anyhow::Result;

    use super::PtySize;

    /// Spawn and control a child process inside a pseudo-terminal.
    pub struct PtyController {
        _private: (),
    }

    impl PtyController {
        /// Spawn `binary` with `args` inside a PTY.
        ///
        /// `env` is the complete child environment after clearing the host process
        /// environment. Callers should pass every variable the child needs.
        pub fn spawn(
            binary: &Path,
            size: PtySize,
            args: &[impl AsRef<str>],
            env: &[(impl AsRef<str>, impl AsRef<str>)],
            cwd: Option<&Path>,
        ) -> Result<Self> {
            let _ = (binary, size, args, env, cwd);
            anyhow::bail!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        pub fn spawn_answering(
            binary: &Path,
            size: PtySize,
            args: &[impl AsRef<str>],
            env: &[(impl AsRef<str>, impl AsRef<str>)],
            cwd: Option<&Path>,
            replies: Vec<super::QueryReply>,
        ) -> Result<Self> {
            let _ = replies;
            Self::spawn(binary, size, args, env, cwd)
        }

        pub fn size(&self) -> PtySize {
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        pub fn inject_bytes(&mut self, bytes: &[u8]) -> Result<()> {
            let _ = bytes;
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
            let _ = (rows, cols);
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        /// Receive one output chunk, waiting up to `timeout`.
        pub fn recv_chunk(&self, timeout: Duration) -> Option<Vec<u8>> {
            let _ = timeout;
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        /// Drain all currently available output for up to `timeout`.
        pub fn drain(&self, timeout: Duration) -> Vec<u8> {
            let _ = timeout;
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        pub fn is_running(&mut self) -> bool {
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        /// Wait for the child to exit and return its exit code.
        pub fn wait_exit(&mut self, timeout: Duration) -> Result<Option<u32>> {
            let _ = timeout;
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }

        pub fn kill(&mut self) -> Result<()> {
            unreachable!("rho-tui-pty requires a Unix PTY or Windows ConPTY")
        }
    }
}

#[cfg(not(any(unix, windows)))]
pub use unsupported::PtyController;
