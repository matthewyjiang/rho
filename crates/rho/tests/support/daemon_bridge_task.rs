//! `rho daemon bridge setup` on Windows where an earlier rho's setup left the
//! bridge a scheduled task, through the real binary and Task Scheduler: it
//! registers the bridge as one of this user's again,
//! which runs it under `conhost --headless` with no console window; a
//! second machine links with it; an update hands the bridge over while the
//! task keeps running; setup again ends the bridge the task left running,
//! and remove deletes the task and ends the bridge. Each machine's tasks
//! go in one Task Scheduler folder, `\rho-test\`, under a name of its own
//! (`RHO_TEST_TASK_FOLDER`), so the tests leave one folder behind, as
//! `schtasks` deletes no folder.

use std::{
    collections::BTreeSet,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::MeshRename, AnyPairing, Client, DaemonIdentity, LinkedMachine, MeshLinkCodeResponse,
    MeshRenameParams, Pairing,
};
use serde::Deserialize;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, WAIT_TIMEOUT},
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
            PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            PROCESS_TERMINATE,
        },
    },
    UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowTextW, IsWindowVisible},
};

use super::{
    serve_http::{swap_running_rho, write_newer_rho, HeldAddress},
    sessions::{Sandbox, DEADLINE},
};

/// The variable a debug build's rho takes as the prefix of its tasks'
/// paths.
const TASK_FOLDER_VARIABLE: &str = "RHO_TEST_TASK_FOLDER";

/// What `rho machines list --json` prints.
#[derive(Debug, Deserialize)]
struct Listed {
    this_machine: DaemonIdentity,
    machines: Vec<LinkedMachine>,
}

/// A machine: its sandbox and daemon, and the prefix of its bridge's task's
/// path. Dropping it deletes the task and ends its bridges, passed or
/// not, before the sandbox stops the daemon.
struct Machine {
    folder: String,
    sandbox: Sandbox,
    _client: Client,
}

impl Machine {
    /// A machine called `name`, its daemon started with its task folder.
    async fn start(name: &str) -> Self {
        let folder = format!("\\rho-test\\{}-", uuid::Uuid::new_v4());
        let sandbox = Sandbox::new();
        let mut daemon = sandbox.rho("fixed");
        daemon.env(TASK_FOLDER_VARIABLE, &folder);
        let (_, client) = sandbox.spawn_daemon(daemon, &[]).await;
        client
            .request::<MeshRename>(&MeshRenameParams::new(name))
            .await
            .unwrap();
        rho_providers::ensure_rustls_ring_provider();
        Self {
            folder,
            sandbox,
            _client: client,
        }
    }

    /// The bridge's task by its full path.
    fn task(&self) -> String {
        format!("{}rho-daemon-http", self.folder)
    }

    /// Runs `rho ARGS`, the executable at `program`, in this machine's
    /// sandbox to its end.
    async fn run(&self, program: &Path, args: &[&str]) -> Output {
        let mut command = tokio::process::Command::from(self.sandbox.rho_at(program, "fixed"));
        command
            .env(TASK_FOLDER_VARIABLE, &self.folder)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        tokio::time::timeout(DEADLINE, command.output())
            .await
            .unwrap_or_else(|_| panic!("rho {args:?} ends"))
            .unwrap()
    }

    /// What `rho ARGS` printed on stdout, which it must succeed.
    async fn said(&self, program: &Path, args: &[&str]) -> String {
        let output = self.run(program, args).await;
        assert!(
            output.status.success(),
            "rho {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// Sets the bridge up on `address` with the rho at `program`: the
    /// pairing string it printed.
    async fn set_up(&self, program: &Path, address: &str) -> Pairing {
        self.set_up_by_earlier_rho();
        let printed = self
            .said(
                program,
                &[
                    "daemon", "bridge", "setup", "--http", address, "--token", "test",
                ],
            )
            .await;
        let Ok(AnyPairing::Token(pairing)) = printed.trim().parse() else {
            panic!("not a version-1 pairing string: {printed:?}");
        };
        pairing
    }

    /// Leaves what an earlier rho's setup left, unless something is there:
    /// only then does setup keep the bridge as a task of its own.
    fn set_up_by_earlier_rho(&self) {
        let definition = self
            .sandbox
            .isolated
            .home
            .join("AppData/Local/rho/rho-daemon-http.xml");
        if definition.exists() {
            return;
        }
        fs::create_dir_all(definition.parent().unwrap()).unwrap();
        let text = "<!-- Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it. -->";
        let utf16: Vec<u8> = std::iter::once(0xFEFF)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        fs::write(&definition, utf16).unwrap();
        let task = self.task();
        let create = ["/create", "/f", "/tn", &task, "/tr", "cmd /c exit"];
        schtasks(&[&create[..], &["/sc", "once", "/st", "00:00"]].concat())
            .expect("the earlier task is registered");
    }

    async fn listed(&self) -> Listed {
        serde_json::from_str(&self.said(rho(), &["machines", "list", "--json"]).await).unwrap()
    }

    /// The bridges on this machine's rho home, as they recorded
    /// themselves: each one's pid by its address.
    fn bridges(&self) -> Vec<(SocketAddr, u32)> {
        #[derive(Deserialize)]
        struct Record {
            #[serde(default)]
            listening: Vec<Listener>,
        }
        #[derive(Deserialize)]
        struct Listener {
            pid: u32,
            address: SocketAddr,
        }
        let path = self
            .sandbox
            .isolated
            .rho_home()
            .join("daemon")
            .join("bridge-store.json");
        let Ok(text) = fs::read_to_string(path) else {
            return Vec::new();
        };
        let record: Record = serde_json::from_str(&text).unwrap();
        record
            .listening
            .into_iter()
            .map(|listener| (listener.address, listener.pid))
            .collect()
    }

    /// The task's status, as `schtasks` prints it in its first row of one
    /// per trigger.
    fn task_status(&self) -> String {
        let rows = schtasks(&["/query", "/tn", &self.task(), "/fo", "csv", "/nh"])
            .expect("the task is registered");
        let row = rows.trim().lines().next().unwrap_or_default();
        let fields: Vec<&str> = row.trim().trim_matches('"').split("\",\"").collect();
        let [_, _, status] = fields[..] else {
            panic!("not a task's row: {rows:?}");
        };
        status.to_owned()
    }

    /// The pid of the running bridge that recorded it listens on `address`.
    fn bridge_on(&self, address: &str) -> Option<u32> {
        let address: SocketAddr = address.parse().unwrap();
        self.bridges()
            .into_iter()
            .find(|(at, pid)| *at == address && runs(*pid))
            .map(|(_, pid)| pid)
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let task = self.task();
        let _ = schtasks(&["/end", "/tn", &task]);
        let _ = schtasks(&["/delete", "/tn", &task, "/f"]);
        for (_, pid) in self.bridges() {
            end_rho(pid);
        }
    }
}

/// The rho under test.
fn rho() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_rho"))
}

/// Runs `schtasks ARGS`: what it printed, when it succeeded, whether it
/// wrote it as UTF-16, as it may a task's XML, or as ASCII.
fn schtasks(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("schtasks")
        .args(args)
        .output()
        .unwrap();
    if !output.status.success() {
        return None;
    }
    let bytes = output.stdout;
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.get(1) == Some(&0);
    Some(if utf16 {
        let units: Vec<u16> = bytes
            .strip_prefix(&[0xFF, 0xFE])
            .unwrap_or(&bytes)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// The text of the first `<name>` element in `xml`.
fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    Some(rest.split_once(&format!("</{name}>"))?.0)
}

/// Whether process `pid` runs.
fn runs(pid: u32) -> bool {
    // SAFETY: the call takes no pointers.
    let process = unsafe {
        OpenProcess(PROCESS_SYNCHRONIZE, /*bInheritHandle*/ 0, pid)
    };
    if process.is_null() {
        return false;
    }
    // SAFETY: `process` is the open handle `OpenProcess` returned, closed
    // once, after a wait that returns at once.
    unsafe {
        let waited = WaitForSingleObject(process, 0);
        CloseHandle(process);
        waited == WAIT_TIMEOUT
    }
}

/// Ends process `pid` if it still runs a `rho` executable, not a process
/// the OS gave an exited bridge's pid to since.
fn end_rho(pid: u32) {
    // SAFETY: the call takes no pointers.
    let process = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            /*bInheritHandle*/ 0,
            pid,
        )
    };
    if process.is_null() {
        return;
    }
    // The longest path Windows names, in UTF-16 units.
    let mut name = vec![0_u16; 32_768];
    let mut length = name.len() as u32;
    // SAFETY: `name` holds `length` u16s, which the call fills and shortens
    // `length` to; `process` is open, with the rights each call needs, and
    // closed once, last.
    unsafe {
        let named =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, name.as_mut_ptr(), &mut length)
                != 0;
        let image = PathBuf::from(String::from_utf16_lossy(&name[..length as usize]));
        let rho = named
            && image
                .file_stem()
                .is_some_and(|stem| stem.eq_ignore_ascii_case("rho"));
        if rho && WaitForSingleObject(process, 0) == WAIT_TIMEOUT {
            TerminateProcess(process, 1);
        }
        CloseHandle(process);
    }
}

/// The Remote Desktop session process `pid` runs in.
fn session_of(pid: u32) -> u32 {
    let mut session = 0;
    // SAFETY: `session` is a u32 the call writes.
    assert_ne!(
        unsafe { ProcessIdToSessionId(pid, &mut session) },
        0,
        "pid {pid}'s session"
    );
    session
}

/// The visible console and terminal windows: what a console program a
/// task starts directly shows, as a terminal window or a console host's.
fn console_windows() -> BTreeSet<(isize, String)> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `found` is the set `console_windows` passed, alive for
        // the whole enumeration, and the buffers are as long as each call
        // is told.
        unsafe {
            let found = &mut *(found as *mut BTreeSet<(isize, String)>);
            if IsWindowVisible(window) == 0 {
                return 1;
            }
            let mut class = [0_u16; 256];
            let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
            let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
            if matches!(
                class.as_str(),
                "ConsoleWindowClass" | "PseudoConsoleWindow" | "CASCADIA_HOSTING_WINDOW_CLASS"
            ) {
                let mut title = [0_u16; 512];
                let len = GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32);
                let title = String::from_utf16_lossy(&title[..len.max(0) as usize]);
                found.insert((window as isize, format!("{class}: {title}")));
            }
            1
        }
    }
    let mut found = BTreeSet::new();
    // SAFETY: `add` reads the set through the pointer only during the call.
    unsafe { EnumWindows(Some(add), &mut found as *mut _ as LPARAM) };
    found
}

/// Whether the bridge at `pairing`'s URL takes its token: the upgrade's
/// status.
async fn upgrade_status(pairing: &Pairing) -> u16 {
    let mut request = pairing.url.as_str().into_client_request().unwrap();
    request.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {}", pairing.token.secret())).unwrap(),
    );
    let (_, response) = tokio::time::timeout(DEADLINE, tokio_tungstenite::connect_async(request))
        .await
        .expect("the bridge answers")
        .expect("the bridge takes the token");
    response.status().as_u16()
}

/// `rho.exe` copied where the test can replace it, as an install is.
struct Install {
    dir: tempfile::TempDir,
}

impl Install {
    fn new() -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        fs::copy(rho(), dir.path().join("rho.exe")).unwrap();
        Self { dir }
    }

    fn rho(&self) -> PathBuf {
        self.dir.path().join("rho.exe")
    }

    /// Replaces the running `rho.exe` as `rho update` does on Windows: the
    /// running file moves aside, and a newer one takes its name.
    fn replace(&self) {
        let staged = self.dir.path().join("rho.new.exe");
        write_newer_rho(&staged);
        let aside = self.dir.path().join("rho.old.exe");
        swap_running_rho(&self.rho(), &staged, &aside);
    }
}

// Covers: setup registers the bridge as a task of this user's, at login
// and at its registration, whose one-minute repetition runs from then on
// rather than from the next login, and `IgnoreNew`, and runs it: the bridge takes the
// token setup printed, and no console window opens for it on this
// desktop, the one the bridge runs on.
// Owner: bridge setup on Windows, through Task Scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_runs_the_bridge_as_a_task_without_a_window() {
    let address = HeldAddress::claim();
    let win = Machine::start("win").await;
    let before = console_windows();

    let pairing = win.set_up(rho(), &address).await;
    let status = upgrade_status(&pairing).await;
    let opened: Vec<String> = console_windows()
        .difference(&before)
        .map(|(_, window)| window.clone())
        .collect();
    let bridge = win.bridge_on(&address).expect("the bridge recorded itself");
    let own_session = session_of(std::process::id());
    let task = schtasks(&["/query", "/tn", &win.task(), "/xml"]).expect("the task is registered");

    assert_eq!(
        (
            status,
            opened,
            (own_session != 0, session_of(bridge) == own_session),
            element(&task, "Interval"),
            element(&task, "RegistrationTrigger").is_some(),
            element(&task, "MultipleInstancesPolicy"),
            element(&task, "LogonType"),
            element(&task, "Command"),
            element(&task, "Arguments").map(|arguments| arguments.starts_with("--headless ")),
        ),
        (
            101,
            Vec::<String>::new(),
            (true, true),
            Some("PT1M"),
            true,
            Some("IgnoreNew"),
            Some("InteractiveToken"),
            Some("conhost.exe"),
            Some(true),
        )
    );
}

// Covers: with each machine's bridge set up as a task, a link string one
// prints is redeemed on the other, whose listening finds its task's
// bridge serving, and each lists the other.
// Owner: daemon mesh listen on Windows, through the machines CLI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn machines_whose_bridges_are_tasks_link() {
    let (on_win, on_other) = (HeldAddress::claim(), HeldAddress::claim());
    let win = Machine::start("win").await;
    let other = Machine::start("box").await;
    win.set_up(rho(), &on_win).await;
    other.set_up(rho(), &on_other).await;

    let offered: MeshLinkCodeResponse =
        serde_json::from_str(&win.said(rho(), &["machines", "link", "--json"]).await).unwrap();
    other
        .said(rho(), &["machines", "link", &offered.pairing])
        .await;

    let names = |listed: Listed| {
        (
            listed.this_machine.name,
            listed
                .machines
                .into_iter()
                .map(|machine| machine.name)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        (names(win.listed().await), names(other.listed().await)),
        (
            ("win".to_owned(), vec!["box".to_owned()]),
            ("box".to_owned(), vec!["win".to_owned()]),
        )
    );
}

// Covers: after an update the task's bridge hands over to the new rho,
// which takes the same token while the task still runs; setup again on
// another port ends that bridge, which the task's end would leave
// running; remove deletes the task and ends the bridge it ran.
// Owner: bridge setup and remove on Windows, through Task Scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_again_and_remove_end_the_bridge_the_task_left() {
    let (first, second) = (HeldAddress::claim(), HeldAddress::claim());
    let win = Machine::start("win").await;
    let install = Install::new();
    let pairing = win.set_up(&install.rho(), &first).await;
    let started = win
        .bridge_on(&first)
        .expect("the task's bridge recorded itself");

    install.replace();
    let successor = win
        .sandbox
        .poll_until("the bridge to hand over to the new rho", async || {
            win.bridge_on(&first).filter(|pid| *pid != started)
        })
        .await;
    let handed_over = upgrade_status(&pairing).await;
    let task_status = win.task_status();

    let again = win.set_up(&install.rho(), &second).await;
    let set_up_again = (runs(successor), upgrade_status(&again).await);
    let last = win
        .bridge_on(&second)
        .expect("the new bridge recorded itself");

    win.said(
        &install.rho(),
        &["daemon", "bridge", "remove", "--token", "test"],
    )
    .await;
    let removed = (
        schtasks(&["/query", "/tn", &win.task()]).is_some(),
        runs(last),
        std::net::TcpListener::bind(&*second).is_ok(),
    );

    assert_eq!(
        (handed_over, task_status.as_str(), set_up_again, removed),
        (101, "Running", (false, 101), (false, false, true))
    );
}
