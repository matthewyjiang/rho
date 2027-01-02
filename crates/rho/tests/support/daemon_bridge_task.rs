//! `rho daemon bridge setup` on Windows, through the real binary and Task
//! Scheduler: it registers a scheduled task of this user's, which keeps the
//! daemon running and opens no console window; a second machine links with
//! it; the task an earlier rho wrote moves its bridge to the daemon, and remove
//! deletes the task. Each machine's tasks
//! go in one Task Scheduler folder, `\rho-test\`, under a name of its own
//! (`RHO_TEST_TASK_FOLDER`), so the tests leave one folder behind, as
//! `schtasks` deletes no folder.

use std::{
    collections::BTreeSet,
    fs,
    net::SocketAddr,
    process::{Output, Stdio},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::MeshRename, Client, DaemonIdentity, LinkedMachine, MeshLinkCodeResponse,
    MeshRenameParams, Pairing, TokenPairing,
};
use serde::Deserialize;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM, WAIT_TIMEOUT},
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    },
    UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowTextW, IsWindowVisible},
};

use super::{
    serve_http::{HeldAddress, Install},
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

/// A machine: its sandbox and daemon, the rho it sets its bridge up with,
/// and the prefix of its bridge's task's path. Dropping it deletes the task,
/// passed or not, before the sandbox ends the bridge, which runs from
/// `install`.
struct Machine {
    folder: String,
    install: Install,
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
            install: Install::new(&sandbox),
            sandbox,
            _client: client,
        }
    }

    /// The bridge's task by its full path.
    fn task(&self) -> String {
        format!("{}rho-daemon-http", self.folder)
    }

    /// Runs the installed `rho ARGS` in this machine's sandbox to its end.
    async fn run(&self, args: &[&str]) -> Output {
        let mut command =
            tokio::process::Command::from(self.sandbox.rho_at(&self.install.rho(), "fixed"));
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
    async fn said(&self, args: &[&str]) -> String {
        let output = self.run(args).await;
        assert!(
            output.status.success(),
            "rho {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// Sets the bridge up on `address`: the pairing string it printed.
    async fn set_up(&self, address: &str) -> TokenPairing {
        let printed = self
            .said(&[
                "daemon", "bridge", "setup", "--http", address, "--token", "test",
            ])
            .await;
        let Ok(Pairing::Token(pairing)) = printed.trim().parse() else {
            panic!("not a version-1 pairing string: {printed:?}");
        };
        pairing
    }

    /// Has the task run the bridge on `address` as an earlier rho's setup
    /// left it, in place of the daemon, once the daemon serves it no more.
    async fn run_as_an_earlier_rho(&self, address: &str) {
        let home = &self.sandbox.isolated;
        let definition = self.definition();
        let earlier = utf16(&fs::read(&definition).unwrap())
            .replace(
                "<!-- Written by `rho daemon service on`",
                &format!("<!-- rho-bridge-pair {{\"url\":\"ws://{address}/ws\",\"listen\":\"{address}\"}} -->\n<!-- Written by `rho daemon bridge setup`"),
            )
            .replace("daemon start", &format!("daemon serve --http {address}"))
            // For the rho the task starts, which moves this machine's task: a
            // task runs in the user's own environment, not the sandbox's.
            .replace(
                "/s /c &quot;",
                &format!(
                    "/s /c &quot;set &quot;{TASK_FOLDER_VARIABLE}={}&quot;&amp;&amp; set &quot;HOME={}&quot;&amp;&amp; ",
                    self.folder,
                    home.home.display()
                ),
            );
        let bytes: Vec<u8> = earlier.encode_utf16().flat_map(u16::to_le_bytes).collect();
        fs::write(&definition, bytes).unwrap();
        fs::remove_file(home.rho_home().join("daemon/network.json")).unwrap();
        self.sandbox
            .poll_until("the daemon to stop listening", async || {
                self.bridge_on(address).is_none().then_some(())
            })
            .await;
        let xml = definition.to_str().unwrap();
        schtasks(&["/create", "/tn", &self.task(), "/xml", xml, "/f"]).expect("the task registers");
    }

    /// The file its task is registered from.
    fn definition(&self) -> std::path::PathBuf {
        let home = &self.sandbox.isolated.home;
        home.join("AppData/Local/rho/rho-daemon-http.xml")
    }

    async fn listed(&self) -> Listed {
        serde_json::from_str(&self.said(&["machines", "list", "--json"]).await).unwrap()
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
    }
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
    let is_utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.get(1) == Some(&0);
    Some(if is_utf16 {
        utf16(bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(&bytes))
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// The text in `bytes`, UTF-16 as a task's definition is.
fn utf16(bytes: &[u8]) -> String {
    let units = bytes.as_chunks::<2>().0.iter();
    let units: Vec<u16> = units.map(|unit| u16::from_le_bytes(*unit)).collect();
    String::from_utf16_lossy(&units)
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
async fn upgrade_status(pairing: &TokenPairing) -> u16 {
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

// Covers: setup registers a task of this user's, at login
// and at its registration, whose one-minute repetition runs from then on
// rather than from the next login, and `IgnoreNew`: the daemon takes the token
// setup printed, and no console window opens for the task on this desktop,
// the one it runs on.
// Owner: bridge setup on Windows, through Task Scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setup_runs_the_bridge_as_a_task_without_a_window() {
    let address = HeldAddress::claim();
    let win = Machine::start("win").await;
    let before = console_windows();

    let pairing = win.set_up(&address).await;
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
    win.set_up(&on_win).await;
    other.set_up(&on_other).await;

    let offered: MeshLinkCodeResponse =
        serde_json::from_str(&win.said(&["machines", "link", "--json"]).await).unwrap();
    other.said(&["machines", "link", &offered.pairing]).await;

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

// Covers: the task an earlier rho wrote, which runs the bridge as a process of
// its own, moves it to the daemon by itself once it starts the updated rho, and
// keeps the daemon running from then on; remove deletes the task and closes
// the address, and the daemon runs on.
// Owner: the removed `rho daemon serve` on Windows, through Task Scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_earlier_bridges_task_moves_it_to_the_daemon() {
    let address = HeldAddress::claim();
    let win = Machine::start("win").await;
    let pairing = win.set_up(&address).await;
    let daemon = win.bridge_on(&address);
    win.run_as_an_earlier_rho(&address).await;
    win.sandbox
        .poll_until("the task to keep the daemon running", async || {
            let text = utf16(&fs::read(win.definition()).ok()?);
            (text.contains("daemon start") && win.bridge_on(&address).is_some()).then_some(())
        })
        .await;

    let moved = (win.bridge_on(&address), upgrade_status(&pairing).await);
    win.said(&["daemon", "bridge", "remove", "--token", "test"])
        .await;
    win.sandbox
        .poll_until("the address to be free", async || {
            std::net::TcpListener::bind(&*address).ok()
        })
        .await;
    let removed = (
        schtasks(&["/query", "/tn", &win.task()]).is_some(),
        daemon.is_some_and(runs),
    );

    assert_eq!((moved, removed), ((daemon, 101), (false, true)));
}
