use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde_json::json;

use crate::{env::IsolatedHome, harness::WaitTimeout, keys::Key, scenario::Step};

const STARTUP: WaitTimeout = WaitTimeout::secs(20, "startup");
const STREAM: WaitTimeout = WaitTimeout::secs(20, "stream response");
const SETTLE: WaitTimeout = WaitTimeout::secs(10, "ui settle");

/// Seed one valid foreign transcript, one transcript misplaced under the
/// launch workspace, and one whose workspace directory is gone. The scenario
/// proves only the valid owner is discoverable and that cleanup removes the
/// orphan.
pub(super) fn setup_sessions_hub(home: &IsolatedHome) -> Result<()> {
    let foreign_cwd = home.path().join("foreign-workspace");
    fs::create_dir_all(&foreign_cwd).context("create foreign session workspace")?;
    write_seed_session(
        home,
        &foreign_cwd,
        &foreign_cwd,
        "11111111-0000-4000-8000-000000000001",
        // Untitled, so its row is named by this message as plain text.
        &["# Fix the **foreign** `workspace` target\n\nIn [the docs](https://x.test)."],
    )?;

    let launch_cwd = std::env::current_dir().context("read launch workspace")?;
    write_seed_session(
        home,
        &launch_cwd,
        &foreign_cwd,
        "22222222-0000-4000-8000-000000000002",
        &["misplaced foreign workspace target"],
    )?;

    let deleted_cwd = home.path().join("deleted-workspace");
    write_seed_session(
        home,
        &deleted_cwd,
        &deleted_cwd,
        "33333333-0000-4000-8000-000000000003",
        &["orphaned workspace target"],
    )?;
    Ok(())
}

/// Writes a format 5 session `id` under `physical_cwd`'s workspace whose
/// history is `texts` as user prompts, one node per prompt.
pub(super) fn write_seed_session(
    home: &IsolatedHome,
    physical_cwd: &Path,
    recorded_cwd: &Path,
    id: &str,
    texts: &[&str],
) -> Result<PathBuf> {
    let session_dir = home
        .home
        .join(".rho/sessions")
        .join(workspace_key(physical_cwd));
    fs::create_dir_all(&session_dir).context("create seeded session directory")?;
    let mut transcript = json!({
        "type": "session",
        "version": 5,
        "id": id,
        "timestamp": "1",
        "cwd": recorded_cwd,
    })
    .to_string()
        + "\n";
    let mut history = Vec::new();
    for (index, text) in texts.iter().enumerate() {
        history.push(json!({"User": [{"Text": text}]}));
        let node = json!({
            "type": "node",
            "id": format!("seed-{index}"),
            "parent_id": index.checked_sub(1).map(|parent| format!("seed-{parent}")),
            "timestamp": (index + 2).to_string(),
            "kind": "commit",
            "transition": {"type": "snapshot", "snapshot": {
                "schema_version": 3,
                "session_id": id,
                "revision": index + 1,
                "history": history,
                "provider": {"provider": "seed", "api": "seed", "model": "seed"},
            }},
            "display_messages": [{"model": index}],
        });
        transcript.push_str(&format!("{node}\n"));
    }
    let path = session_dir.join(format!("1_{id}.jsonl"));
    fs::write(&path, transcript).context("write seeded session transcript")?;
    Ok(path)
}

pub(super) fn workspace_key(cwd: &Path) -> String {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let display = cwd.to_string_lossy();
    let encoded = display
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>();
    let hash = display.as_bytes().iter().fold(FNV_OFFSET, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    });
    format!("{encoded}-{hash:016x}")
}

/// Find the untitled foreign session by its Markdown first message's first
/// line, as plain text. Reject direct and hub-based resume of it, then browse and
/// resume a local session. Exercise directory-wide delete by cancelling,
/// confirming with a filter typed, and verifying the current session survives.
/// Finally, clean up the session whose directory is gone; the delete runs in
/// the background and the hub refreshes without its cleanup row.
pub(super) const SESSIONS_HUB_STEPS: &[Step] = &[
    Step::Phase("create_saved_session"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    // Short enough that its row's `last:` shows it whole.
    Step::SubmitText("hub target"),
    Step::WaitText {
        text: "fixture response: hub target",
        timeout: STREAM,
    },
    Step::Phase("start_fresh_session"),
    // /new is refused while a model turn is running. The reply is visible
    // before the turn receipt, so wait for that receipt before resetting.
    Step::WaitText {
        text: "Worked for",
        timeout: STREAM,
    },
    Step::SubmitText("/new"),
    Step::WaitTextGone {
        text: "fixture response: hub target",
        timeout: SETTLE,
    },
    Step::Phase("reject_misplaced_foreign_transcript"),
    Step::SubmitText("/resume 22222222"),
    Step::WaitText {
        text: "no session found matching '22222222'",
        timeout: SETTLE,
    },
    Step::Phase("reject_direct_cross_directory_resume"),
    Step::SubmitText("/resume 11111111"),
    Step::WaitText {
        text: "could not resume session: the session belongs to",
        timeout: SETTLE,
    },
    Step::Phase("open_sessions_hub"),
    Step::SubmitText("/sessions"),
    Step::WaitText {
        text: "All sessions",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "Fix the foreign workspace target",
        timeout: SETTLE,
    },
    Step::Phase("reject_cross_directory_resume"),
    // The cleanup row for the missing directory leads the list.
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Esc back",
        timeout: SETTLE,
    },
    // Foreign sessions stay listed but cannot be resumed from here.
    Step::WaitText {
        text: "Enter unavailable",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "start Rho in that directory to resume this session",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "All sessions",
        timeout: SETTLE,
    },
    Step::Key(Key::Up),
    Step::Key(Key::Up),
    // Rows label sessions by stored title, so confirm the saved session by
    // its last user message in the row preview.
    Step::Key(Key::Down),
    Step::WaitText {
        text: "last: hub target",
        timeout: SETTLE,
    },
    Step::Key(Key::Up),
    Step::Phase("browse_directory"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Esc back",
        timeout: SETTLE,
    },
    Step::Phase("resume_from_directory"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "resumed session",
        timeout: SETTLE,
    },
    Step::Phase("reopen_hub"),
    Step::SubmitText("/sessions"),
    Step::WaitText {
        text: "All sessions",
        timeout: SETTLE,
    },
    Step::Phase("cancel_directory_delete"),
    // Past the leading cleanup row to this directory's "All sessions".
    Step::Key(Key::Down),
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "Delete all sessions in",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Delete all sessions in",
        timeout: SETTLE,
    },
    Step::AssertText("All sessions"),
    Step::Phase("confirm_directory_delete_keeps_current"),
    // The directory row's badge.
    Step::TypeIntoField("current dir"),
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "Delete all sessions in",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    // The notice ends `, kept the current session`, which a sandbox's long
    // workspace path cuts from the status line: none deleted says the same.
    Step::WaitText {
        text: "deleted 0 sessions in",
        timeout: SETTLE,
    },
    Step::Phase("current_session_delete_is_refused"),
    // Reopen without the filter.
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "All sessions",
        timeout: SETTLE,
    },
    Step::SubmitText("/sessions"),
    Step::WaitText {
        text: "All sessions",
        timeout: SETTLE,
    },
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "cannot delete the current session",
        timeout: SETTLE,
    },
    Step::Phase("clean_up_missing_directories"),
    Step::Key(Key::Home),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Delete sessions for missing directories?",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "cleaned up 1 session",
        timeout: SETTLE,
    },
    Step::WaitTextGone {
        text: "MISSING DIRECTORIES",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "All sessions",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];
