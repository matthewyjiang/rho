//! What the composer holds after the daemon refused or accepted a prompt
//! whose turn was stopped at once.

use std::{
    ffi::CString, fs, io::Write as _, os::unix::ffi::OsStrExt as _, path::PathBuf, thread,
    time::Duration,
};

use rho_protocol::{
    methods::{SessionCancel, SessionMcpReload},
    JobState, JobSummary, SessionCancelParams, SessionMcpReloadParams,
};
use rho_tui_pty::{
    IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, ScreenModel, WaitTimeout,
};
use tokio::{sync::oneshot, time::timeout};

use super::seen_state::OtherClient;

const WAIT: WaitTimeout = WaitTimeout::secs(30, "the prompt's turn");

/// The rows of the composer, whose first starts with its prompt mark.
fn composer(screen: &ScreenModel) -> Vec<String> {
    let rows = screen.rows_text();
    let first = rows.iter().rposition(|row| row.starts_with("> "));
    rows[first.expect("the composer shows")..]
        .iter()
        .map(|row| row.trim().to_owned())
        .take_while(|row| !row.starts_with('─') && !row.starts_with('╰'))
        .collect()
}

// Covers: a prompt refused because its turn was cancelled before it began
// comes back to the composer. What was typed while the terminal waited for
// the daemon's answer stays a draft of its own below it, and an Enter pressed
// then doesn't send the refused prompt again.
// Owner: interactive TUI, as one of several daemon clients.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_prompt_and_a_newer_draft_both_stay() {
    for (typed, left) in [
        ("newer draft", vec!["> refused prompt", "", "newer draft"]),
        ("\r", vec!["> refused prompt"]),
    ] {
        let home = IsolatedHome::new().unwrap();
        let size = PtySize { rows: 24, cols: 80 };
        let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size);
        let mut tui = PtyHarness::spawn_named(&plan, "refused_prompt").unwrap();
        tui.wait_for_text("gpt-5.5", WAIT).unwrap();
        tui.submit_text("one").unwrap();
        tui.wait_for_text("fixture response: one", WAIT).unwrap();
        tui.wait_for_text("session titled:", WAIT).unwrap();
        let mut client = OtherClient::connect(&home).await;
        let ended = |job: &JobSummary| job.state.ended();
        let job = client.session_job("at rest", ended).await;
        let session = job.session.unwrap();

        // Starting an MCP server on a reload keeps the session's runtime from
        // the prompt's turn, and this one's start ends only once `release`
        // exists.
        let started = home.config_path.with_file_name("started");
        let name = CString::new(started.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let release = home.config_path.with_file_name("release");
        let mut config = fs::OpenOptions::new()
            .append(true)
            .open(&home.config_path)
            .unwrap();
        writeln!(
            config,
            r#"
[mcp.servers.held]
transport = "stdio"
command = "sh"
args = ["-c", ": > '{}'; while [ ! -e '{}' ]; do sleep 0.05; done"]"#,
            started.display(),
            release.display()
        )
        .unwrap();
        drop(config);
        let reload = SessionMcpReloadParams::new(session.clone());
        let reloader = OtherClient::connect(&home).await.client;
        let reload =
            tokio::spawn(async move { reloader.request::<SessionMcpReload>(&reload).await });
        // The open returns once the server opens the pipe too.
        let (opened, starts) = oneshot::channel();
        thread::spawn(move || opened.send(fs::File::open(started).is_ok()));
        let starts = timeout(Duration::from_secs(30), starts).await;
        assert!(starts.expect("the reload starts the server").unwrap());

        // Pasted: letters typed one by one can arrive together on a busy
        // machine, and the Enter after such a burst adds a line instead.
        tui.paste("refused prompt").unwrap();
        tui.wait_for_text("> refused prompt", WAIT).unwrap();
        // In one write, so the terminal has it all as it sends the prompt.
        tui.inject_bytes(format!("\r{typed}").as_bytes()).unwrap();

        let running = |job: &JobSummary| job.state == JobState::Running;
        client.session_job("running its prompt", running).await;
        client
            .client
            .request::<SessionCancel>(&SessionCancelParams { session })
            .await
            .unwrap();

        // How the refused turn ended; until then the screen is the old one.
        tui.wait_for_text("Stopped after", WAIT).unwrap();
        fs::write(&release, "").unwrap();
        reload.await.unwrap().unwrap();
        tui.wait_for_screen("the refused prompt above the draft", WAIT, |screen| {
            composer(screen) == left
        })
        .unwrap();
        tui.inject_key(&Key::Ctrl('c')).unwrap();
        tui.wait_for_text_gone("> refused prompt", WAIT).unwrap();
        assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
    }
}

// Covers: a prompt whose turn was cancelled once it began stays in the
// transcript, and does not come back to the composer too.
// Owner: interactive TUI
#[test]
fn an_accepted_prompt_stays_in_the_transcript() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize { rows: 24, cols: 80 };
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size);
    let mut tui = PtyHarness::spawn_named(&plan, "accepted_prompt").unwrap();
    tui.wait_for_text("gpt-5.5", WAIT).unwrap();
    tui.submit_text("fixture gated reply").unwrap();
    tui.wait_for_text("reply waiting for release", WAIT)
        .unwrap();

    tui.inject_key(&Key::Esc).unwrap();
    tui.wait_for_text("interrupted", WAIT).unwrap();

    let shown = tui.screen().contents();
    assert_eq!(shown.matches("fixture gated reply").count(), 1, "{shown}");
    assert!(!composer(tui.screen())[0].contains("fixture"), "{shown}");
    assert_eq!(tui.quit_with_exit_command().unwrap(), 0);
}
