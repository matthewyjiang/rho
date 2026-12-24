//! The commands that open the list of sessions, and the sessions they list.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde_json::json;

use super::{DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
};

/// Seeds one session of another folder, and one misplaced under the launch
/// folder.
fn setup(home: &IsolatedHome) -> Result<()> {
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

// Covers: `/resume` lists this folder's sessions alone, one by its Markdown
// prompt as plain text; typing a `d` and a space filters and deletes nothing,
// and Del asks first; `/sessions` lists every folder's; and `/resume <id>`
// finds no transcript saved under a folder other than its own.
// Owner: interactive TUI
pub(super) const SCENARIO: Scenario = Scenario::new(
    "session_commands",
    "List this folder's sessions with /resume, delete one, and list every folder's with /sessions",
    DEFAULT_SIZE,
    STEPS,
    /*smoke*/ false,
)
.with_setup(setup);

const STEPS: &[Step] = &[
    Step::Phase("create_saved_session"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    // Markdown, which the list shows as plain text, as `fixture response`
    // renders it.
    Step::SubmitText("resume **delete** `target`"),
    Step::WaitText {
        text: "fixture response: resume delete target",
        timeout: STREAM,
    },
    // `/new` is refused during a turn, whose reply shows before its end.
    Step::WaitText {
        text: "Worked for",
        timeout: STREAM,
    },
    Step::SubmitText("/new"),
    Step::WaitTextGone {
        text: "fixture response: resume delete target",
        timeout: SETTLE,
    },
    Step::Phase("misplaced_transcript"),
    Step::SubmitText("/resume 22222222"),
    Step::WaitText {
        text: "no session found matching '22222222'",
        timeout: SETTLE,
    },
    Step::Phase("this_folders_sessions"),
    Step::SubmitText("/resume"),
    Step::WaitText {
        text: "Sessions · ",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "resume delete target",
        timeout: SETTLE,
    },
    Step::AssertTextGone("foreign workspace target"),
    Step::Phase("filter_with_a_d"),
    Step::TypeIntoField("delete target"),
    Step::WaitText {
        text: "Search  > delete target",
        timeout: SETTLE,
    },
    Step::AssertText("resume delete target"),
    Step::Phase("cancel_delete"),
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "Enter delete",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Enter delete",
        timeout: SETTLE,
    },
    Step::AssertText("resume delete target"),
    Step::Phase("confirm_delete"),
    Step::Key(Key::Delete),
    Step::WaitText {
        text: "Enter delete",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "no matches",
        timeout: STREAM,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "no sessions",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Sessions · ",
        timeout: SETTLE,
    },
    Step::Phase("every_folders_sessions"),
    Step::SubmitText("/sessions"),
    Step::WaitText {
        text: "Fix the foreign workspace target",
        timeout: SETTLE,
    },
    Step::AssertTextGone("misplaced foreign"),
    Step::ExitCommand,
];
