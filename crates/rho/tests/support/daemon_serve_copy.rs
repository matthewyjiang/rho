//! `rho daemon serve --http` from a Scoop install: it runs from a copy, so
//! nothing runs from Scoop's app directory and `scoop update` can replace
//! rho; the daemon it starts runs from a copy of its own; and once an update
//! replaced the installed rho, the bridge moves onto a fresh copy of the new
//! one.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

use pretty_assertions::assert_eq;
use rho_protocol::{methods::Status, StatusParams};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};

use super::{
    serve_http::{next_line, status_without_token, took_over, write_newer_rho, HeldAddress, Lines},
    sessions::{Sandbox, DEADLINE},
};

/// rho installed as Scoop lays it out, where the test can update it.
struct ScoopInstall {
    root: tempfile::TempDir,
}

impl ScoopInstall {
    fn new() -> Self {
        let install = Self {
            root: tempfile::TempDir::new().unwrap(),
        };
        fs::create_dir_all(install.rho().parent().unwrap()).unwrap();
        rho_tui_pty::copy_program(env!("CARGO_BIN_EXE_rho").as_ref(), &install.rho());
        install
    }

    fn rho(&self) -> PathBuf {
        self.root
            .path()
            .join("scoop/apps/rho/current")
            .join(format!("rho{}", std::env::consts::EXE_SUFFIX))
    }

    /// Updates rho as `scoop update` does once nothing runs from its app
    /// directory: the installed file goes, which Windows refuses while a
    /// process runs it, and a newer one takes its path.
    fn update(&self) {
        let staged = self.root.path().join("rho.new");
        write_newer_rho(&staged);
        fs::remove_file(self.rho()).expect("no process runs the installed rho");
        fs::rename(&staged, self.rho()).unwrap();
    }
}

/// The files in `dir`, a directory of copies, but one being written.
fn copies(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with(".partial-"))
        .collect()
}

/// The file process `pid` runs, where the OS says: on Linux.
fn running_file(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    return fs::read_link(format!("/proc/{pid}/exe")).ok();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// Ends the bridge serving at the end, passed or not, and waits until its
/// copies can be removed: then it has exited and freed the port.
struct Serving {
    pid: u32,
    copies: PathBuf,
}

impl Drop for Serving {
    fn drop(&mut self) {
        super::kill(self.pid);
        let started = std::time::Instant::now();
        while fs::remove_dir_all(&self.copies).is_err() && started.elapsed() < DEADLINE {
            // timing-ok: poll interval of a DEADLINE tripwire loop in Drop cleanup
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// Reads `lines` until the bridge says `listening`, keeping in `serving`
/// the pid of the last process a server started in its place.
async fn until_listening(lines: &mut Lines, listening: &str, serving: &mut u32) {
    loop {
        let line = next_line(lines).await;
        if line == listening {
            return;
        }
        if let Some(pid) = took_over(&line) {
            *serving = pid;
        }
    }
}

// Covers: a Scoop install's bridge runs from a copy in the rho home, so
// nothing runs the installed rho and an update can replace it; the daemon
// it starts runs from a daemon copy, not the bridge's; and once an update
// replaced the installed rho, the bridge moves onto a fresh copy of it on
// the same address.
// Owner: rho daemon serve, run from a copy.
#[tokio::test]
async fn a_scoop_bridge_runs_from_a_copy_and_moves_onto_the_updated_rho() {
    let address = HeldAddress::claim();
    let sandbox = Sandbox::new();
    let state = sandbox.isolated.rho_home().join("daemon");
    let install = ScoopInstall::new();
    let mut command = tokio::process::Command::from(sandbox.rho_at(&install.rho(), "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    let mut serving = Serving {
        pid: server.id().unwrap(),
        copies: state.join("bridge-bin"),
    };

    until_listening(&mut stderr, &listening, &mut serving.pid).await;
    let bridge_copies = fs::canonicalize(&serving.copies).unwrap();
    let first = copies(&bridge_copies);
    assert_eq!(first.len(), 1, "{first:?}");
    // On Windows the installed rho started the copy and exited; elsewhere
    // the copy runs as the same process.
    if cfg!(windows) {
        let exited = tokio::time::timeout(DEADLINE, server.wait())
            .await
            .expect("the installed rho exits once its copy runs")
            .unwrap();
        assert!(exited.success(), "{exited:?}");
    }
    if let Some(file) = running_file(serving.pid) {
        assert_eq!(
            Some(file),
            first.first().map(|name| bridge_copies.join(name))
        );
    }

    // A paired device's WebSocket starts the daemon before the bridge
    // accepts it.
    let mut rotate = sandbox.rho("fixed");
    rotate
        .args(["daemon", "token", "rotate", "desk"])
        .stdout(Stdio::piped());
    let rotated = rotate.output().unwrap();
    assert!(rotated.status.success(), "{rotated:?}");
    let token = String::from_utf8(rotated.stdout).unwrap();
    let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {}", token.trim())).unwrap(),
    );
    let (desk, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let daemon = sandbox
        .connect()
        .await
        .request::<Status>(&StatusParams {})
        .await
        .unwrap()
        .pid;
    let daemon_copies = fs::canonicalize(state.join("bin")).unwrap();
    let daemon_copy = copies(&daemon_copies);
    assert_eq!(daemon_copy.len(), 1, "{daemon_copy:?}");
    if let Some(file) = running_file(daemon) {
        assert_eq!(
            Some(file),
            daemon_copy.first().map(|name| daemon_copies.join(name))
        );
    }
    drop(desk);

    install.update();
    until_listening(&mut stderr, &listening, &mut serving.pid).await;
    let second = copies(&bridge_copies);
    let fresh: Vec<_> = second.difference(&first).collect();
    assert_eq!(fresh.len(), 1, "{first:?} then {second:?}");
    if let Some(file) = running_file(serving.pid) {
        assert_eq!(file, bridge_copies.join(fresh[0]));
    }
    assert_eq!(status_without_token(&address).await, 401);
}
