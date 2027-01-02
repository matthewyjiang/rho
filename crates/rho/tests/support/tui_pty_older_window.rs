//! A terminal left open while rho was updated, whose next daemon speaks a newer
//! protocol.

use std::path::PathBuf;

use rho_protocol::{
    ErrorCode, Message, MessageReader, MessageWriter, ProtocolVersion, Response, RpcError,
    VersionMismatch, PROTOCOL_VERSION,
};
use rho_tui_pty::{IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, WaitTimeout};
use tokio::net::UnixListener;

const WAIT: WaitTimeout = WaitTimeout::secs(20, "the terminal to follow its daemon");
const REFUSED: &str = "this window is running an older Rho";

/// Answers every hello as a daemon of the next protocol major does.
async fn refuse_all(daemon: UnixListener) {
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major + 1, 0);
    let mismatch = VersionMismatch::between(newer, PROTOCOL_VERSION).unwrap();
    while let Ok((stream, _)) = daemon.accept().await {
        let (read, write) = stream.into_split();
        let Ok(Some(hello)) = MessageReader::new(read).read_line().await else {
            continue;
        };
        let Ok(Message::Request(hello)) = Message::parse(&hello) else {
            continue;
        };
        let refusal = RpcError::new(ErrorCode::VersionMismatch, mismatch.to_string())
            .with_data(serde_json::to_value(mismatch).unwrap());
        // The client may leave as soon as it has read the refusal.
        let _ = MessageWriter::new(write)
            .write(&Message::Response(Response {
                id: Some(hello.id),
                outcome: Err(refusal),
            }))
            .await;
    }
}

// Covers: a window left open across an update to a newer protocol says what to
// do once, not again for a command or a message after it, and the message stays
// typed.
// Owner: interactive TUI as a daemon client
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_older_than_its_daemon_says_so_once_and_keeps_the_message() {
    let home = IsolatedHome::new().unwrap();
    let size = PtySize {
        rows: 40,
        cols: 200,
    };
    let plan = RhoLaunchPlan::matrix(PathBuf::from(env!("CARGO_BIN_EXE_rho")), &home, size);
    let mut tui = PtyHarness::spawn_named(&plan, "older_window").unwrap();
    tui.wait_for_text("gpt-5.5", WAIT).unwrap();
    tui.submit_text("before").unwrap();
    tui.wait_for_turn_end("fixture response: before", WAIT)
        .unwrap();
    let socket = home.daemon_socket().unwrap();
    let stopped = home
        .command(env!("CARGO_BIN_EXE_rho"))
        .args(["daemon", "stop"])
        .output()
        .unwrap();
    assert!(stopped.status.success(), "{stopped:?}");
    tokio::spawn(refuse_all(UnixListener::bind(socket).unwrap()));
    tui.wait_for_text(REFUSED, WAIT).unwrap();

    tui.submit_text("/new").unwrap();
    tui.type_text("after").unwrap();
    tui.wait_for_text("> after", WAIT).unwrap();
    tui.settle_plain_text_input();
    tui.inject_key(&Key::Enter).unwrap();
    // Sent and given back, the message is editable again.
    tui.type_text(" all").unwrap();
    tui.wait_for_text("> after all", WAIT).unwrap();

    let screen = tui.screen().contents();
    assert_eq!(screen.matches(REFUSED).count(), 1, "{screen}");
    assert_eq!(screen.matches("could not").count(), 0, "{screen}");
    let _ = tui.kill();
}
