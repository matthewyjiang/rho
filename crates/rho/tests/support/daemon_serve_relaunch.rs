//! `rho daemon serve --http` on Windows moving onto a replaced executable:
//! once an update renames the running `rho.exe` aside and puts a new one at
//! its path, the server starts the new one with its arguments and exits,
//! and the new one listens on the same address.

use std::{fs, path::PathBuf, process::Stdio};

use pretty_assertions::assert_eq;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{
    serve_http::{free_port, next_line, status_without_token, took_over, write_newer_rho},
    sessions::{Sandbox, DEADLINE},
};

/// `rho.exe` copied where the test can replace it, as an install is.
struct Install {
    dir: tempfile::TempDir,
}

impl Install {
    fn new() -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        fs::copy(env!("CARGO_BIN_EXE_rho"), dir.path().join("rho.exe")).unwrap();
        Self { dir }
    }

    fn rho(&self) -> PathBuf {
        self.dir.path().join("rho.exe")
    }

    /// Replaces the running `rho.exe` as `rho update` does on Windows: the
    /// running file moves aside, and a new one takes its name. The new one
    /// is stamped now, as a newer build's file differs from the old.
    fn replace(&self, case: &str, server: u32, sharing: Option<u32>) -> std::io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let staged = self.dir.path().join("rho.new.exe");
        write_newer_rho(&staged);
        let _reader = sharing.map(|mode| {
            fs::File::options()
                .read(true)
                .share_mode(mode)
                .open(self.rho())
                .unwrap()
        });
        if let Err(error) = fs::rename(self.rho(), self.dir.path().join("rho.old.exe")) {
            self.users(case, server);
            eprintln!(
                "SHARE {case} aside-error {}",
                error.raw_os_error().unwrap_or(-1)
            );
            return Err(error);
        }
        eprintln!("SHARE {case} aside-ok");
        fs::rename(&staged, self.rho()).unwrap();
        Ok(())
    }

    fn users(&self, case: &str, server: u32) {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "ntdll")]
        extern "system" {
            fn NtQueryInformationFile(
                file: std::os::windows::io::RawHandle,
                status: *mut usize,
                info: *mut usize,
                len: u32,
                class: u32,
            ) -> i32;
        }
        let Ok(file) = fs::File::open(self.rho()) else {
            eprintln!("SHARE {case} query-unavailable");
            return;
        };
        let mut status = [0usize; 2];
        let mut info = [0usize; 64];
        // SAFETY: synchronous file, two-word IO_STATUS_BLOCK and aligned, initialized
        // FileProcessIdsUsingFileInformation buffer. Only inspect complete replies.
        let result = unsafe {
            NtQueryInformationFile(
                file.as_raw_handle(),
                status.as_mut_ptr(),
                info.as_mut_ptr(),
                std::mem::size_of_val(&info) as u32,
                47,
            )
        };
        let count = info[0] as u32 as usize;
        if result != 0 || count >= info.len() {
            eprintln!("SHARE {case} query-unavailable");
            return;
        }
        let users = &info[1..][..count];
        let test = std::process::id() as usize;
        let server = server as usize;
        let other = users.iter().any(|&id| id != test && id != server);
        eprintln!(
            "SHARE {case} users test={} server={} other={other}",
            users.contains(&test),
            users.contains(&server)
        );
    }
}

/// Ends the server that took over once the test is done with it, passed or
/// not, and waits until its executable, `exe`, can be removed: then it has
/// exited, freed the port, and its install can go.
struct Successor {
    pid: u32,
    exe: PathBuf,
}

impl Drop for Successor {
    fn drop(&mut self) {
        super::kill(self.pid);
        let started = std::time::Instant::now();
        while fs::remove_file(&self.exe).is_err() && started.elapsed() < DEADLINE {
            // timing-ok: poll interval of a DEADLINE tripwire loop in Drop cleanup
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

// Covers: on Windows a server whose executable an update replaced starts
// the new one with its arguments and its stderr, then exits, and the new
// one waits for it and listens on the same address.
// Owner: rho daemon serve upgrade in place (Windows relaunch).
#[tokio::test]
async fn a_replaced_server_hands_its_address_to_the_new_rho() {
    scenario("first", None).await;
}

#[tokio::test]
async fn b_deny_delete() {
    scenario("deny", Some(3)).await;
}

#[tokio::test]
async fn c_allow_delete() {
    scenario("allow", Some(7)).await;
}

#[tokio::test]
async fn d_fresh_after_controls() {
    scenario("last", None).await;
}

async fn scenario(case: &str, sharing: Option<u32>) {
    let sandbox = Sandbox::new();
    let install = Install::new();
    let address = format!("127.0.0.1:{}", free_port());
    let mut command = tokio::process::Command::from(sandbox.rho_at(&install.rho(), "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    assert_eq!(next_line(&mut stderr).await, listening);

    eprintln!("\nSHARE {case} listening");
    let replaced = install.replace(case, server.id().unwrap(), sharing);
    if case == "deny" && replaced.is_err() {
        assert_eq!(replaced.unwrap_err().raw_os_error(), Some(32));
        server.kill().await.unwrap();
        return;
    }
    replaced.unwrap();
    let pid = loop {
        if let Some(pid) = took_over(&next_line(&mut stderr).await) {
            break pid;
        }
    };
    let _successor = Successor {
        pid,
        exe: install.rho(),
    };
    let exited = tokio::time::timeout(DEADLINE, server.wait())
        .await
        .expect("the server exits once its successor runs")
        .unwrap();
    assert!(exited.success(), "{exited:?}");
    assert_eq!(next_line(&mut stderr).await, listening);
    assert_eq!(status_without_token(&address).await, 401);
    eprintln!("SHARE {case} takeover-401");
    assert_ne!(case, "deny");
}
