use super::*;
use crate::{CdpError, Connection};
use pretty_assertions::assert_eq;
use std::os::unix::process::ExitStatusExt;
use std::time::Duration;

// Covers: the browser's exit fails waiting calls even while another process
// still holds the browser's end of the pipe open (on Windows a concurrently
// spawned child can inherit it), so calls never hang on a dead browser.
// Owner: process watcher
#[tokio::test]
async fn the_browser_exiting_fails_calls_while_the_pipe_stays_open() {
    // This test keeps the browser's ends of the pipe, standing in for a
    // process that inherited them.
    let (_browser_reads, to_browser) = std::io::pipe().unwrap();
    let (from_browser, _browser_writes) = std::io::pipe().unwrap();
    let (connection, pipe_end) = Connection::spawn_watched(from_browser, to_browser).unwrap();
    let child = tokio::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let mut process = Process::watch(child, connection.closer(), pipe_end);

    let waiting = tokio::spawn({
        let connection = connection.clone();
        async move {
            connection
                .call_raw("Page.waiting", serde_json::json!({}))
                .await
        }
    });
    process.kill();
    let status = tokio::time::timeout(Duration::from_secs(10), process.exited())
        .await
        .unwrap()
        .expect("the exit status");

    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert_eq!(
        waiting.await.unwrap(),
        Err(CdpError::Closed {
            method: "Page.waiting".to_owned(),
            reason: CloseReason::Exited(status),
        })
    );
}
