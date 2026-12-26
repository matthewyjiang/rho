//! What the composer holds after the daemon refused or accepted a prompt
//! whose turn was stopped at once.

use std::{
    ffi::CString, fs, os::unix::ffi::OsStrExt as _, os::unix::fs::OpenOptionsExt as _,
    path::PathBuf, time::Duration,
};

use rho_protocol::{methods::SessionCancel, SessionCancelParams};
use rho_tui_pty::{
    IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, ScreenModel, WaitTimeout,
};
use tokio::time::timeout;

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
        let client = OtherClient::connect(&home).await;
        let session = client.jobs.jobs.iter().find_map(|job| job.session.clone());
        let session = session.expect("the open session's job is listed");

        // The turn reads the config before it begins its prompt, and this
        // pipe holds up whoever reads it.
        let config = &home.config_path;
        let whole = fs::read(config).unwrap();
        let pipe = config.with_file_name("config.pipe");
        let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        fs::rename(&pipe, config).unwrap();
        tui.type_text("refused prompt").unwrap();
        tui.wait_for_text("> refused prompt", WAIT).unwrap();
        // In one write, so the terminal has it all as it sends the prompt.
        tui.inject_bytes(format!("\r{typed}").as_bytes()).unwrap();
        let reader = async {
            loop {
                let opened = fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(config);
                if let Ok(reader) = opened {
                    break reader;
                }
                tokio::task::yield_now().await;
            }
        };
        let reader = timeout(Duration::from_secs(30), reader).await;
        let reader = reader.expect("a turn reads the config");
        let finished = config.with_file_name("config.finished");
        fs::write(&finished, &whole).unwrap();
        fs::rename(&finished, config).unwrap();
        client
            .client
            .request::<SessionCancel>(&SessionCancelParams { session })
            .await
            .unwrap();
        drop(reader);

        // How the refused turn ended; until then the screen is the old one.
        tui.wait_for_text("Stopped after", WAIT).unwrap();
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
