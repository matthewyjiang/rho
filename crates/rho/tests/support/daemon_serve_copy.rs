//! `rho daemon serve --http` from a Scoop install: it runs from a copy, so
//! nothing runs from Scoop's app directory and `scoop update` can replace
//! rho, and once an update replaced the installed rho it moves onto a fresh
//! copy of the new one.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::SystemTime,
};

use pretty_assertions::assert_eq;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::sessions::{Sandbox, DEADLINE};

/// What the line says, before the new process's pid, once a server on
/// Windows started another to take its place: a copy, or after an upgrade
/// the installed rho.
const TOOK_OVER: &str = " as process ";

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
        fs::copy(env!("CARGO_BIN_EXE_rho"), install.rho()).unwrap();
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
        fs::copy(env!("CARGO_BIN_EXE_rho"), &staged).unwrap();
        fs::File::options()
            .write(true)
            .open(&staged)
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();
        fs::remove_file(self.rho()).expect("no process runs the installed rho");
        fs::rename(&staged, self.rho()).unwrap();
    }
}

/// The copies the bridge runs from, in `rho_home`.
fn copies_dir(rho_home: &Path) -> PathBuf {
    rho_home.join("daemon/bridge-bin")
}

fn copies(rho_home: &Path) -> BTreeSet<String> {
    fs::read_dir(copies_dir(rho_home))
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

/// Ends the server serving at the end, passed or not, and waits until its
/// copies can be removed: then it has exited and freed the port.
struct Serving<'a> {
    pid: u32,
    rho_home: &'a Path,
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        super::kill(self.pid);
        let started = std::time::Instant::now();
        while fs::remove_dir_all(copies_dir(self.rho_home)).is_err() && started.elapsed() < DEADLINE
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// A loopback port nothing listens on now. Not port 0: on Windows the
/// server that takes over binds the address it was started with again.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Reads `lines` until the server says `listening`, within [`DEADLINE`]
/// each, keeping in `serving` the pid of the last process a server started
/// in its place.
async fn until_listening(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStderr>>,
    listening: &str,
    serving: &mut u32,
) {
    loop {
        let line = tokio::time::timeout(DEADLINE, lines.next_line())
            .await
            .expect("the server prints a line")
            .unwrap()
            .expect("the server's stderr stays open");
        if line == listening {
            return;
        }
        if let Some(pid) = line
            .split_once(TOOK_OVER)
            .and_then(|(_, rest)| rest.split(' ').next())
            .and_then(|pid| pid.parse().ok())
        {
            *serving = pid;
        }
    }
}

// Covers: a Scoop install's bridge runs from a copy in the rho home, so
// nothing runs the installed rho and an update can replace it, and once one
// did, the bridge moves onto a fresh copy of the new rho on the same
// address.
// Owner: rho daemon serve, run from a copy.
#[tokio::test]
async fn a_scoop_bridge_runs_from_a_copy_and_moves_onto_the_updated_rho() {
    let sandbox = Sandbox::new();
    let rho_home = sandbox.isolated.rho_home();
    let install = ScoopInstall::new();
    let address = format!("127.0.0.1:{}", free_port());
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
        rho_home: &rho_home,
    };

    until_listening(&mut stderr, &listening, &mut serving.pid).await;
    let copies_dir = fs::canonicalize(copies_dir(&rho_home)).unwrap();
    let first = copies(&rho_home);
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
        assert_eq!(Some(file), first.first().map(|name| copies_dir.join(name)));
    }

    install.update();
    until_listening(&mut stderr, &listening, &mut serving.pid).await;
    let second = copies(&rho_home);
    let fresh: Vec<_> = second.difference(&first).collect();
    assert_eq!(fresh.len(), 1, "{first:?} then {second:?}");
    if let Some(file) = running_file(serving.pid) {
        assert_eq!(file, copies_dir.join(fresh[0]));
    }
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
