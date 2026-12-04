use std::{num::NonZeroU16, num::NonZeroU32, path::Path, time::Duration};

use base64::Engine as _;
use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        HostShellInputParams, HostShellOpenParams, HostShellResizeParams, HostStreamEnd,
        HostStreamId, HostStreamReadParams, ShellInputLimit, HOST_SHELL_INPUT_MAX_BYTES,
    },
    Caller, ClientEnvironment, ClientInfo, ConnectionId, ErrorCode, ShellService as _,
};

use super::super::{
    machine::Machine,
    machine_test_support::{caller, host, machine_in},
};

/// Failure bound for each wait on what a shell prints. The tests
/// synchronize on the output itself, never on time.
const DEADLINE: Duration = Duration::from_secs(20);

/// ConPTY's query for the cursor, which it waits on before printing
/// anything, and a terminal's answer to it.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
const CURSOR_ANSWER: &[u8] = b"\x1b[1;1R";

/// A machine whose shell is `/bin/sh` in a home of its own, or on Windows
/// `cmd.exe` with the test's environment.
fn shell_machine(home: &Path) -> Machine {
    if cfg!(windows) {
        let environment: Vec<(String, String)> = ClientEnvironment::of_this_process()
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let environment: Vec<(&str, &str)> = environment
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        return machine_in(&environment);
    }
    let path = std::env::var("PATH").unwrap();
    machine_in(&[
        ("PATH", &path),
        ("SHELL", "/bin/sh"),
        ("HOME", home.to_str().unwrap()),
    ])
}

/// A shell opened through the machine, and what it printed so far.
struct Shell<'a> {
    machine: &'a Machine,
    caller: Caller,
    id: HostStreamId,
    printed: Vec<u8>,
    /// How many ConPTY cursor queries were answered.
    answered: usize,
}

impl<'a> Shell<'a> {
    /// Opens a shell in `folder`, of 80 by 24 cells, with `GREETING=hi`.
    async fn open(machine: &'a Machine, caller: Caller, folder: &Path) -> Self {
        let variables = [("GREETING".to_owned(), "hi".to_owned())]
            .into_iter()
            .collect();
        let params = HostShellOpenParams::new(host(folder), "xterm-test", cells(80), cells(24))
            .with_variables(variables);
        let id = machine.open(caller.clone(), params).await.unwrap().shell;
        Self {
            machine,
            caller,
            id,
            printed: Vec::new(),
            answered: 0,
        }
    }

    fn type_in(&self, text: &str) {
        self.machine
            .input(
                &self.caller,
                HostShellInputParams::new(self.id.clone(), text.as_bytes()),
            )
            .unwrap();
    }

    /// Reads once, answering ConPTY's cursor queries: what the read
    /// answered, and its ending.
    async fn read(&mut self, max_bytes: u32) -> (usize, Option<HostStreamEnd>) {
        let params = HostStreamReadParams::new(
            self.id.clone(),
            self.printed.len() as u64,
            NonZeroU32::new(max_bytes).unwrap(),
        );
        let read = tokio::time::timeout(DEADLINE, self.caller.read_stream(params))
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "the shell printed nothing more in {DEADLINE:?}; so far: {}",
                    self.text()
                )
            })
            .unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(read.data)
            .unwrap();
        self.printed.extend(&bytes);
        let queries = self
            .printed
            .windows(CURSOR_QUERY.len())
            .filter(|window| *window == CURSOR_QUERY)
            .count();
        for _ in self.answered..queries {
            self.machine
                .input(
                    &self.caller,
                    HostShellInputParams::new(self.id.clone(), CURSOR_ANSWER),
                )
                .unwrap();
        }
        self.answered = queries;
        (bytes.len(), read.end)
    }

    /// Reads until the shell printed `wanted`.
    async fn wait_for(&mut self, wanted: &str) {
        while !self.text().contains(wanted) {
            let (_, end) = self.read(1 << 20).await;
            assert!(
                end.is_none(),
                "the shell ended {end:?} before printing {wanted:?}: {}",
                self.text()
            );
        }
    }

    /// Reads to the stream's end.
    async fn ending(&mut self) -> HostStreamEnd {
        loop {
            if let (_, Some(end)) = self.read(1 << 20).await {
                return end;
            }
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.printed).into_owned()
    }
}

fn cells(count: u16) -> NonZeroU16 {
    NonZeroU16::new(count).unwrap()
}

/// What echoes `TERM` and the client's `GREETING`, then exits with 7.
fn echo_then_exit() -> [&'static str; 2] {
    if cfg!(windows) {
        ["echo %TERM% %GREETING%\r", "exit 7\r"]
    } else {
        ["echo \"$TERM $GREETING\"\r", "exit 7\r"]
    }
}

// Covers: a shell starts in its folder with the login environment, `TERM`
// and the client's variables, prints what typing into it runs, and ends
// its stream with its exit code after the last of what it printed.
// Owner: daemon host shell (ConPTY on Windows).
#[tokio::test]
async fn a_shell_runs_what_is_typed_and_ends_with_its_exit_code() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let mut shell = Shell::open(&machine, caller(), home.path()).await;
    let [echo, exit] = echo_then_exit();

    shell.type_in(echo);
    shell.wait_for("xterm-test hi").await;
    shell.type_in(exit);

    assert_eq!(shell.ending().await, HostStreamEnd::exited(7));
}

// Covers: a resize reaches the shell's terminal in order with what is
// typed after it, so a program asking its size then sees the new one.
// Owner: daemon host shell.
#[cfg(unix)]
#[tokio::test]
async fn a_resize_reaches_the_shells_terminal_before_later_input() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let mut shell = Shell::open(&machine, caller(), home.path()).await;

    machine
        .resize(
            &shell.caller,
            HostShellResizeParams::new(shell.id.clone(), cells(100), cells(30)),
        )
        .unwrap();
    shell.type_in("echo \"size: $(stty size)\"\r");

    shell.wait_for("size: 30 100").await;
}

/// Whether process `pid` runs, a zombie not counted.
#[cfg(unix)]
fn running(pid: i32) -> bool {
    // SAFETY: kill with signal 0 only checks the process exists.
    let exists = unsafe { libc::kill(pid, 0) } == 0;
    let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit(") ")
            .next()
            .is_some_and(|rest| rest.starts_with('Z'))
    });
    exists && !zombie
}

/// The number `text` prints after `label=`.
#[cfg(unix)]
fn printed_pid(text: &str, label: &str) -> i32 {
    let marker = format!("{label}=");
    text.match_indices(&marker)
        .filter_map(|(at, _)| {
            let digits: String = text[at + marker.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .next()
        .unwrap_or_else(|| panic!("no {marker} in {text}"))
}

// Covers: closing a shell's stream, as a closed terminal or connection
// does, ends the shell and the job running in its foreground, so nothing
// it started outlives its terminal.
// Owner: daemon host shell.
#[cfg(unix)]
#[tokio::test]
async fn closing_a_shells_stream_ends_the_shell_and_its_foreground_job() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let mut shell = Shell::open(&machine, caller(), home.path()).await;

    shell.type_in("echo \"shell=$$\"; sh -c 'echo \"job=$$.\"; exec sleep 1000'\r");
    // Only the output ends the job's pid with `.` and a new line; the
    // echoed command line has a `"` after it.
    shell.wait_for(".\r\n").await;
    let text = shell.text();
    let pids = [printed_pid(&text, "shell"), printed_pid(&text, "job")];
    assert!(pids.iter().all(|pid| running(*pid)), "{text}");
    shell.caller.close_stream(&shell.id);

    let deadline = tokio::time::Instant::now() + DEADLINE;
    while pids.iter().any(|pid| running(*pid)) {
        assert!(tokio::time::Instant::now() < deadline, "{pids:?} still run");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// Covers: a shell flooding its terminal while the client reads slowly
// never has more than the stream's 64 KiB waiting in the daemon: no read
// answers more, however long the client left it.
// Owner: daemon host shell.
#[cfg(unix)]
#[tokio::test]
async fn a_flood_waits_for_the_client_within_the_streams_budget() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let mut shell = Shell::open(&machine, caller(), home.path()).await;
    shell.type_in("yes flood\r");
    shell.wait_for("flood\r\nflood").await;

    let mut largest = 0;
    for _ in 0..10 {
        // Room for the flood to pass the budget, were it not held to it.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (read, end) = shell.read(16 << 20).await;
        assert_eq!(end, None);
        largest = largest.max(read);
    }
    shell.caller.close_stream(&shell.id);

    assert!(largest <= 64 * 1024, "one read answered {largest} bytes");
}

// Covers: input a shell is not reading waits in the daemon up to
// HOST_SHELL_INPUT_MAX_BYTES; input past it is refused whole, naming the
// limit and the bytes asked.
// Owner: daemon host shell.
#[cfg(unix)]
#[tokio::test]
async fn input_past_what_the_daemon_holds_unread_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let mut shell = Shell::open(&machine, caller(), home.path()).await;
    shell.type_in("echo \"ready$((6*7))\"; sleep 1000\r");
    shell.wait_for("ready42").await;
    let paste = vec![b'x'; HOST_SHELL_INPUT_MAX_BYTES as usize];
    let input = |bytes: &[u8]| {
        machine.input(
            &shell.caller,
            HostShellInputParams::new(shell.id.clone(), bytes),
        )
    };

    let first = input(&paste);
    let second = input(&paste).unwrap_err();
    shell.caller.close_stream(&shell.id);

    assert!(first.is_ok(), "{first:?}");
    assert_eq!(second.error_code(), Some(ErrorCode::ShellInputFull));
    assert_eq!(
        second.data,
        Some(
            serde_json::to_value(ShellInputLimit::new(
                HOST_SHELL_INPUT_MAX_BYTES,
                u64::from(HOST_SHELL_INPUT_MAX_BYTES)
            ))
            .unwrap()
        )
    );
}

// Covers: stream ids repeat across connections, and what one connection
// types reaches only its own shell; another stream of it, such as a
// file's, is no shell, while a shell that ended takes input and does
// nothing.
// Owner: daemon host shell.
#[tokio::test]
async fn input_reaches_only_the_shell_of_its_own_connection() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let other = Caller::new(
        ConnectionId::new(2),
        ClientInfo {
            name: "other".to_owned(),
            version: "0".to_owned(),
        },
    );
    let mut mine = Shell::open(&machine, caller(), home.path()).await;
    let mut theirs = Shell::open(&machine, other, home.path()).await;
    assert_eq!(mine.id, theirs.id);
    let [_, exit] = echo_then_exit();

    mine.type_in("echo mine\r");
    theirs.type_in(exit);
    let their_end = theirs.ending().await;
    mine.wait_for("mine").await;
    let file = theirs.caller.open_stream().unwrap();
    let not_a_shell = machine
        .input(
            &theirs.caller,
            HostShellInputParams::new(file.id().clone(), b"x"),
        )
        .unwrap_err();
    let after_exit = machine.input(
        &theirs.caller,
        HostShellInputParams::new(theirs.id.clone(), b"x"),
    );
    mine.caller.close_stream(&mine.id);

    assert_eq!(their_end, HostStreamEnd::exited(7));
    assert!(!theirs.text().contains("mine"), "{}", theirs.text());
    assert_eq!(not_a_shell.error_code(), Some(ErrorCode::InvalidParams));
    assert!(after_exit.is_ok(), "{after_exit:?}");
}

// Covers: a shell asked for in a relative folder is refused as the
// client's mistake, and one in a folder that is not there as the
// machine's, opening no stream either way.
// Owner: daemon host shell.
#[tokio::test]
async fn a_shell_outside_a_folder_does_not_start() {
    let home = tempfile::tempdir().unwrap();
    let machine = shell_machine(home.path());
    let missing = home.path().join("missing");
    let caller = caller();

    let mut refused = Vec::new();
    for folder in [
        rho_protocol::methods::HostPath::new("relative"),
        host(&missing),
    ] {
        let params = HostShellOpenParams::new(folder, "xterm", cells(80), cells(24));
        refused.push(
            machine
                .open(caller.clone(), params)
                .await
                .unwrap_err()
                .error_code(),
        );
    }

    assert_eq!(
        refused,
        [
            Some(ErrorCode::InvalidParams),
            Some(ErrorCode::HostCallFailed)
        ]
    );
}
