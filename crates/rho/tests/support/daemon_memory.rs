//! What a loaded session costs the daemon in memory (#1927): its history,
//! its saved tree and the transcript its clients replay share one copy of
//! the conversation, rather than each holding its own. And what the daemon
//! keeps of sessions once they unload: next to nothing.

use futures_util::future::join_all;
use rho_protocol::SessionId;
use serde_json::json;

use super::sessions::{settled_job, Sandbox, UNLOAD_SOON};

/// How many turns the session takes, each a shell call whose output the
/// fixture answers with, so each turn saves its output twice.
const TURNS: usize = 40;

/// Bytes of output each turn's shell call prints: base64 of this many
/// random bytes, in lines of 200 characters.
const RANDOM_BYTES: usize = 375_000;

/// How far the daemon's memory may grow per byte the session saved. One
/// copy of the conversation is one byte per byte saved; the replay buffer,
/// whose size is fixed (`REPLAY_BUFFER_BYTES`), and the session's other
/// state stay well under another. Measured over three runs: 1.53 to 1.58
/// with #1927's fix; 3.11 with only the SDK's history shared; 7.11 before.
const MAX_GROWTH_PER_SAVED_BYTE: f64 = 2.0;

/// Bytes the first turn's shell call prints in the test of unloaded
/// sessions, before base64: enough that the daemon frees blocks of several
/// megabytes, as a long transcript or a large tool output makes it.
const LARGE_RANDOM_BYTES: usize = 12_000_000;

/// How many sessions take turns at once after that one, so the daemon
/// allocates on several threads, each of which glibc gives an arena.
const BUSY_SESSIONS: usize = 4;

/// How many turns each of them takes.
const BUSY_TURNS: usize = 6;

/// Bytes each of their shell calls prints, before base64.
const BUSY_RANDOM_BYTES: usize = 1_500_000;

/// How much of what the sessions saved the daemon may keep once all of
/// them unloaded: the few pages glibc keeps for each thread and arena.
/// Measured over three runs on a 192-core host: 0.30 to 0.35 with the
/// daemon's mmap threshold; 1.68 to 2.81 with glibc's own.
const MAX_KEPT_PER_SAVED_BYTE: f64 = 0.5;

/// The daemon's resident anonymous memory, in bytes.
fn anonymous_memory(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kib: u64 = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"))
        .and_then(|value| value.trim().strip_suffix("kB"))
        .and_then(|value| value.trim().parse().ok())
        .expect("RssAnon in /proc/<pid>/status");
    kib * 1024
}

// Covers: a loaded session takes about one copy of its conversation in the
// daemon. Before #1927 the SDK's history, every save's snapshot, the
// session file's cached tree and the feed's replay transcript each held a
// copy of every tool output, about 7 bytes per byte saved, so a long thread
// took hundreds of megabytes until it unloaded.
//
// Measured as resident memory, with glibc told to serve every allocation
// above 64 KiB from its own mapping, so freed copies leave at once: what
// stays resident is what the session holds. glibc only, like the setting.
// Owner: daemon session memory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loaded_session_holds_about_one_copy_of_its_conversation() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "[output]\nmax_output_bytes = 1048576\n");
    let mut command = sandbox.rho("tool-call");
    command
        .env("MALLOC_MMAP_THRESHOLD_", "65536")
        .env("MALLOC_ARENA_MAX", "2");
    let (daemon, client) = sandbox.spawn_daemon(command, &[]).await;
    let session = sandbox.new_session(&client).await;
    let before = anonymous_memory(daemon.id());

    for turn in 0..TURNS {
        let call = shell_call(turn, RANDOM_BYTES);
        sandbox.prompt_tool_call(&client, &session, &call).await;
        settled_job(&sandbox, &client, &session).await;
    }
    let grown = anonymous_memory(daemon.id()).saturating_sub(before);
    let saved = saved_bytes(&sandbox, &session);

    // Each turn saves its output twice, as the result and as the reply, so
    // a shorter file means turns that did not run as the ratio assumes.
    let printed = TURNS * RANDOM_BYTES * 4 / 3;
    assert!(
        saved >= 2 * printed as u64,
        "the session saved {saved} bytes for {printed} bytes of output; did every turn run?"
    );
    let per_saved_byte = grown as f64 / saved as f64;
    assert!(
        per_saved_byte <= MAX_GROWTH_PER_SAVED_BYTE,
        "the daemon grew {grown} bytes for a session that saved {saved} bytes: \
         {per_saved_byte:.2} per byte saved, over {MAX_GROWTH_PER_SAVED_BYTE}"
    );
}

// Covers: once sessions unload, the memory their turns took goes back to
// the system. glibc raises its mmap threshold to the size of each large
// block it frees, after which each thread's arena keeps up to twice that
// free at its top, and the trim after an unload leaves arenas' tops alone,
// so a daemon that ran many sessions kept gigabytes no session used.
//
// Measured with glibc as the daemon sets it up, which the test above
// overrides. glibc only, like the setting.
// Owner: daemon session memory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_memory_unloaded_sessions_took_goes_back_to_the_system() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "[output]\nmax_output_bytes = 33554432\n");
    let (daemon, client) = sandbox
        .spawn_daemon(sandbox.rho("tool-call"), &UNLOAD_SOON)
        .await;
    let before = anonymous_memory(daemon.id());

    let large = sandbox.new_session(&client).await;
    let call = shell_call(0, LARGE_RANDOM_BYTES);
    sandbox.prompt_tool_call(&client, &large, &call).await;
    settled_job(&sandbox, &client, &large).await;
    let mut sessions = join_all((0..BUSY_SESSIONS).map(async |_| {
        let session = sandbox.new_session(&client).await;
        for turn in 0..BUSY_TURNS {
            let call = shell_call(turn, BUSY_RANDOM_BYTES);
            sandbox.prompt_tool_call(&client, &session, &call).await;
            settled_job(&sandbox, &client, &session).await;
        }
        session
    }))
    .await;
    sessions.push(large);
    for session in &sessions {
        sandbox.wait_unloaded(session, 1).await;
    }
    let saved: u64 = sessions
        .iter()
        .map(|session| saved_bytes(&sandbox, session))
        .sum();

    // The trim runs once the sweep that unloaded the last session ends.
    let allowed = (saved as f64 * MAX_KEPT_PER_SAVED_BYTE) as u64;
    let kept = std::cell::Cell::new(0);
    sandbox
        .poll_until_seeing(
            "the daemon to return the memory of the unloaded sessions",
            || format!(" (kept {} of the {saved} bytes saved)", kept.get()),
            async || {
                kept.set(anonymous_memory(daemon.id()).saturating_sub(before));
                (kept.get() <= allowed).then_some(())
            },
        )
        .await;
}

/// The fixture's tool call `turn`: a shell call that prints base64 of
/// `bytes` random bytes, in lines of 200 characters.
fn shell_call(turn: usize, bytes: usize) -> serde_json::Value {
    json!({
        "id": format!("call-{turn}"),
        "name": "bash",
        "arguments": {
            "command": format!("head -c {bytes} /dev/urandom | base64 -w 200"),
        },
    })
}

/// The size of `session`'s file.
fn saved_bytes(sandbox: &Sandbox, session: &SessionId) -> u64 {
    std::fs::metadata(
        sandbox
            .session_dir(session)
            .expect("the session saved")
            .join("session.jsonl"),
    )
    .unwrap()
    .len()
}
