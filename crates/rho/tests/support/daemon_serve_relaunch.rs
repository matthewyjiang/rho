//! `rho daemon serve --http` on Windows moving onto a replaced executable:
//! once an update renames the running `rho.exe` aside and puts a new one at
//! its path, the server starts the new one with its arguments and exits,
//! and the new one listens on the same address.

use std::{fs, path::PathBuf, process::Stdio, time::SystemTime};

use pretty_assertions::assert_eq;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::sessions::{Sandbox, DEADLINE};

/// What the line a server prints once its successor runs says, before
/// the successor's pid.
const TOOK_OVER: &str = " as process ";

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
    fn replace(&self) {
        let staged = self.dir.path().join("rho.new.exe");
        fs::copy(env!("CARGO_BIN_EXE_rho"), &staged).unwrap();
        fs::File::options()
            .write(true)
            .open(&staged)
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();
        fs::rename(self.rho(), self.dir.path().join("rho.old.exe")).unwrap();
        fs::rename(&staged, self.rho()).unwrap();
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
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// A loopback port nothing listens on now. Not port 0: the server that
/// takes over binds the address it was started with again.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The next line on `lines`, within [`DEADLINE`].
async fn next_line(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStderr>>) -> String {
    tokio::time::timeout(DEADLINE, lines.next_line())
        .await
        .expect("the server prints a line")
        .unwrap()
        .expect("the server's stderr stays open")
}

// Covers: on Windows a server whose executable an update replaced starts
// the new one with its arguments and its stderr, then exits, and the new
// one waits for it and listens on the same address.
// Owner: rho daemon serve upgrade in place (Windows relaunch).
#[tokio::test]
async fn a_replaced_server_hands_its_address_to_the_new_rho() {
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

    install.replace();
    let took_over = loop {
        let line = next_line(&mut stderr).await;
        if line.contains(TOOK_OVER) {
            break line;
        }
    };
    let _successor = Successor {
        pid: took_over
            .rsplit(TOOK_OVER)
            .next()
            .and_then(|rest| rest.split(' ').next())
            .and_then(|pid| pid.parse().ok())
            .unwrap_or_else(|| panic!("no pid in {took_over:?}")),
        exe: install.rho(),
    };
    let exited = tokio::time::timeout(DEADLINE, server.wait())
        .await
        .expect("the server exits once its successor runs")
        .unwrap();
    assert!(exited.success(), "{exited:?}");
    assert_eq!(next_line(&mut stderr).await, listening);
    let _ = rustls::crypto::ring::default_provider().install_default();
    let answered = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{address}/ws"))
        .send()
        .await
        .unwrap();
    assert_eq!(answered.status().as_u16(), 401);
}
