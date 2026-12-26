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

/// rho installed as Scoop lays it out in a sandbox's folder, where the test
/// can update it.
struct ScoopInstall {
    root: PathBuf,
}

impl ScoopInstall {
    fn new(sandbox: &Sandbox) -> Self {
        let install = Self {
            root: sandbox.isolated.path().join("install"),
        };
        fs::create_dir_all(install.rho().parent().unwrap()).unwrap();
        rho_tui_pty::copy_program(env!("CARGO_BIN_EXE_rho").as_ref(), &install.rho());
        install
    }

    fn rho(&self) -> PathBuf {
        self.root
            .join("scoop/apps/rho/current")
            .join(format!("rho{}", std::env::consts::EXE_SUFFIX))
    }

    /// Updates rho as `scoop update` does once nothing runs from its app
    /// directory: the installed file goes, which Windows refuses while a
    /// process runs it, and a newer one takes its path.
    fn update(&self) {
        let staged = self.root.join("rho.new");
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
    let install = ScoopInstall::new(&sandbox);
    let mut command = tokio::process::Command::from(sandbox.rho_at(&install.rho(), "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    let mut serving = server.id().unwrap();

    until_listening(&mut stderr, &listening, &mut serving).await;
    let bridge_copies = fs::canonicalize(state.join("bridge-bin")).unwrap();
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
    if let Some(file) = running_file(serving) {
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
    until_listening(&mut stderr, &listening, &mut serving).await;
    let second = copies(&bridge_copies);
    let fresh: Vec<_> = second.difference(&first).collect();
    assert_eq!(fresh.len(), 1, "{first:?} then {second:?}");
    if let Some(file) = running_file(serving) {
        assert_eq!(file, bridge_copies.join(fresh[0]));
    }
    assert_eq!(status_without_token(&address).await, 401);
}

// Covers: a test that panics while its bridge runs from a copy leaves none
// running. The copy is no child of the test, so it outlives the handle the
// test started it with; the sandbox ends it, and what it held of the test's
// output closes, so whoever reads that is not kept waiting.
// Owner: daemon test sandbox teardown (process).
#[cfg(windows)]
#[tokio::test]
async fn a_test_that_panics_leaves_no_bridge_running() {
    let address = HeldAddress::claim();
    let sandbox = Sandbox::new();
    let install = ScoopInstall::new(&sandbox);
    let mut command = tokio::process::Command::from(sandbox.rho_at(&install.rho(), "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    // In either order: the installed rho names the copy it started, and the
    // copy says it listens.
    let (mut copy, mut listens) = (None, false);
    while copy.is_none() || !listens {
        let line = next_line(&mut stderr).await;
        listens |= line == listening;
        copy = copy.or_else(|| took_over(&line));
    }
    let serving = copy.unwrap();
    drop(server);
    let without_its_handle = status_without_token(&address).await;

    let test = tokio::spawn(async move {
        let _sandbox = sandbox;
        panic!("a test fails halfway, on purpose");
    });
    let panicked = test.await.is_err_and(|error| error.is_panic());
    let output_closed = tokio::time::timeout(DEADLINE, async {
        while let Ok(Some(_)) = stderr.next_line().await {}
    })
    .await
    .is_ok();
    if !output_closed {
        // The bridge must not outlive a failed test either.
        super::kill(serving);
    }

    assert_eq!(
        (without_its_handle, panicked, output_closed),
        (401, true, true),
        "the bridge (pid {serving}) serves without its handle, and is gone after the panic"
    );
}
