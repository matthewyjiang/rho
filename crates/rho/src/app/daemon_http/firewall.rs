//! What this machine's own firewall does to a bridge, asked where rho knows
//! how: on macOS by the program that listens, on Windows by its process.

use std::{net::SocketAddr, path::PathBuf};

/// What to tell a person whose firewall keeps other machines from the bridge
/// that listens on `listen`, run by `program` as the process `pid`; `None`
/// when it lets them through, or cannot be read. Asks only for the one it
/// needs.
#[cfg_attr(
    not(any(target_os = "macos", windows)),
    expect(clippy::unused_async, reason = "only their firewalls are asked")
)]
pub(crate) async fn warning(
    listen: SocketAddr,
    program: impl FnOnce() -> Option<PathBuf>,
    pid: impl FnOnce() -> Option<u32>,
) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let _ = pid;
        let program = program()?;
        super::macos_firewall::bridge_warning(&program, listen.ip()).await
    }
    #[cfg(windows)]
    {
        let _ = program;
        let pid = pid();
        super::windows_firewall::bridge_warning(listen, pid).await
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (listen, program, pid);
        None
    }
}
