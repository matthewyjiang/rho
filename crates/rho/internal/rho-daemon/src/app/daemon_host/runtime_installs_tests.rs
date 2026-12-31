use std::{ffi::CString, fs::File, io::Write as _, os::unix::ffi::OsStrExt as _, sync::Arc};

use pretty_assertions::assert_eq;
use rho_protocol::{AgentRuntime, HostService as _, RuntimeInstallParams};

use super::*;
use crate::app::daemon_host::{machine::Machine, machine_test_support::caller};
use rho_daemon_link::daemon::Ending;
use rho_other_agents::claude_runtime::{
    executable::{resolve_in, Missing},
    install::test_support::{Login, RUNS},
};

/// An install whose npm says its pid, then waits for the test.
struct Held {
    login: Login,
    installs: Arc<RuntimeInstalls>,
    shutdown: Shutdown,
}

impl Held {
    fn new() -> Self {
        let login = Login::isolated();
        let gate = login.path("gate");
        let path = CString::new(gate.as_os_str().as_bytes()).unwrap();
        // SAFETY: `path` is a live, NUL-terminated C string.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let waits = format!(
            "echo $$ > '{}'; read -r go < '{}'",
            login.path("pid").display(),
            gate.display()
        );
        let login = login.with_npm(RUNS, &waits);
        let shutdown = Shutdown::default();
        Self {
            installs: Arc::new(RuntimeInstalls::new(&login.rho_home(), &shutdown)),
            login,
            shutdown,
        }
    }

    fn login(&self) -> LoginEnvironment {
        LoginEnvironment {
            variables: self.login.environment(),
            without_npm: "no npm",
        }
    }

    /// Asks for the install, as a connection does.
    fn ask(&self) -> tokio::task::JoinHandle<Result<(), RpcError>> {
        let (installs, login) = (Arc::clone(&self.installs), self.login());
        tokio::spawn(async move { installs.claude(login).await })
    }

    /// Waits until npm runs and waits, and answers what lets it go on.
    async fn npm_waits(&self) -> File {
        let gate = self.login.path("gate");
        // Opens once npm opened it to read.
        tokio::task::spawn_blocking(move || File::options().write(true).open(gate))
            .await
            .unwrap()
            .unwrap()
    }
}

// Covers: the install is the daemon's, not the connection's: it goes on when
// the one that asked is gone, calls meanwhile join it and get its answer, and
// npm runs once. While it runs it counts as work an upgrade waits for.
// Owner: the daemon's runtime installs.
#[tokio::test]
async fn an_install_outlives_who_asked_and_later_calls_join_it() {
    let held = Held::new();
    let asked = held.ask();
    let mut gate = held.npm_waits().await;
    asked.abort();
    assert!(asked.await.unwrap_err().is_cancelled());

    let during = held.installs.under_way();
    // Polled in order, so both joined before npm goes on.
    let (one, other, ()) = tokio::join!(
        held.installs.claude(held.login()),
        held.installs.claude(held.login()),
        async { gate.write_all(b"go\n").unwrap() },
    );

    assert_eq!((one, other), (Ok(()), Ok(())));
    assert_eq!(
        (
            during,
            held.installs.under_way(),
            held.login.npm_calls().len()
        ),
        (1, 0, 1)
    );
    assert!(held.login.own_copy().is_file());
}

// Covers: a daemon that stops, or restarts, mid-install kills npm before it
// ends, tells who asked, leaves nothing to be found as an adapter, and starts
// no install after.
// Owner: the daemon's runtime installs.
#[tokio::test]
async fn a_stopping_daemon_leaves_no_npm_and_no_adapter() {
    let held = Held::new();
    let asked = held.ask();
    let _gate = held.npm_waits().await;
    let pid: i32 = std::fs::read_to_string(held.login.path("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    held.shutdown.request(Ending::Restart, |_| {});
    held.installs.stopped().await;

    let failed = |answer: Result<(), RpcError>| answer.unwrap_err().error_code();
    assert_eq!(
        (
            rho_tui_pty::process_is_running(pid),
            failed(asked.await.unwrap()),
            failed(held.installs.claude(held.login()).await),
            held.login.own_copy().exists(),
        ),
        (
            false,
            Some(ErrorCode::HostCallFailed),
            Some(ErrorCode::HostCallFailed),
            false
        )
    );
}

// Covers: an adapter only the login's PATH has does not count as installed,
// since the client that saw none would still see none: the call installs
// rho's own copy, which that client's lookup then finds. A runtime rho cannot
// install is refused.
// Owner: `rho/runtime/install` (machine.rs).
#[tokio::test]
async fn an_adapter_only_the_login_has_is_installed_for_the_client_too() {
    let login = Login::isolated().with_npm(RUNS, "");
    login.program("claude-agent-acp", RUNS);
    let client_bin = login.path("client-bin");
    std::fs::create_dir(&client_bin).unwrap();
    std::fs::copy(login.bin().join("node"), client_bin.join("node")).unwrap();
    let own_copy = login.own_copy();
    let client_finds = || {
        resolve_in(Some(client_bin.as_os_str()), Some(&own_copy))
            .map(|found| found.path().to_owned())
    };
    let environment = [("PATH", login.bin())]
        .map(|(name, value)| (name.to_owned(), value.to_str().unwrap().to_owned()))
        .into_iter()
        .collect();
    let machine = Machine::with_environment(&login.rho_home(), environment);
    let install = |runtime| machine.install_runtime(caller(), RuntimeInstallParams::new(runtime));

    let before = client_finds();
    let refused = install(AgentRuntime::Devin).await.map(drop);
    let installed = install(AgentRuntime::ClaudeCli).await.map(drop);

    assert_eq!(before, Err(Missing::Adapter));
    assert_eq!(
        refused.unwrap_err().error_code(),
        Some(ErrorCode::InvalidParams)
    );
    assert_eq!(installed, Ok(()));
    assert_eq!(client_finds(), Ok(own_copy.clone()));
}
