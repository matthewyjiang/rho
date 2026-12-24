use super::*;

pub(super) const PERMISSIONS_COMMAND_SCENARIO: Scenario = Scenario::new(
    "permissions_command",
    "Change permission modes by slash command without skipping the classifier gate",
    PtySize {
        rows: 14,
        cols: 100,
    },
    PERMISSIONS_COMMAND_STEPS,
    /*smoke*/ false,
)
.with_env(OPENAI_KEY_ENV);

pub(super) const PERMISSIONS_AUTO_SAVED_CLASSIFIER_SCENARIO: Scenario = Scenario::new(
    "permissions_auto_saved_classifier",
    "Turn Auto on with a classifier model saved after the session opened",
    PtySize {
        rows: 14,
        cols: 100,
    },
    PERMISSIONS_AUTO_SAVED_CLASSIFIER_STEPS,
    /*smoke*/ false,
)
.with_env(OPENAI_KEY_ENV);

// Covers: stale session options hide a newly configured Auto from both pickers and cycling.
// Owner: interactive TUI as a daemon client
pub(super) const PERMISSIONS_AUTO_CHOICES: Scenario = Scenario::new(
    "permissions_auto_choices",
    "Offer Auto before any mode change after saving a classifier",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "Allow edits ·",
            timeout: STARTUP,
        },
        Step::SubmitText("open the session"),
        Step::WaitText {
            text: "fixture response: open the session",
            timeout: STREAM,
        },
        Step::Custom(save_classifier_model),
        Step::Custom(check_auto_choices),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_env(OPENAI_KEY_ENV)
.with_args(&["--permission-mode", "allow_edits"]);

fn check_auto_choices(harness: &mut crate::PtyHarness) -> anyhow::Result<()> {
    const PICKER: &str = "Permission mode · Type to search";
    harness.submit_text("/permissions")?;
    harness.wait_for_text(PICKER, SETTLE)?;
    harness.assert_screen_contains("Auto")?;
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text_gone(PICKER, SETTLE)?;
    daemon_config::open_category(harness, "permission mode", PICKER)?;
    harness.assert_screen_contains("Auto")?;
    daemon_config::close_config(harness)?;
    harness.assert_screen_contains("Allow edits ·")?;
    harness.inject_key(&Key::Alt('m'))?;
    harness.wait_for_text("Auto ·", SETTLE)
}

/// Saves a classifier model to the isolated home's config, as `/config`, an
/// editor or another client would, behind this screen's back.
fn save_classifier_model(harness: &mut crate::PtyHarness) -> anyhow::Result<()> {
    use std::io::Write;

    let config = harness
        .working_directory()
        .and_then(std::path::Path::parent)
        .ok_or_else(|| anyhow::anyhow!("matrix workspace has no isolated home parent"))?
        .join("home/.rho/config.toml");
    let mut file = std::fs::OpenOptions::new().append(true).open(config)?;
    file.write_all(
        b"\n[internal_agents.permission-classifier]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\nauth = \"api-key\"\n",
    )?;
    Ok(())
}

// Covers: a classifier model saved after the session opened, which neither
// this screen's pickers nor the session's options know of, lets
// `/permissions auto` turn Auto on rather than refuse it as not offered, and
// a later picker dismissal does not ask for a classifier model again.
// Owner: interactive TUI as a daemon client
const PERMISSIONS_AUTO_SAVED_CLASSIFIER_STEPS: &[Step] = &[
    Step::WaitText {
        text: "Bypass ·",
        timeout: STARTUP,
    },
    Step::SubmitText("open the session"),
    Step::WaitText {
        text: "fixture response: open the session",
        timeout: STREAM,
    },
    Step::Custom(save_classifier_model),
    Step::SubmitText("/permissions auto"),
    Step::WaitText {
        text: "Auto ·",
        timeout: SETTLE,
    },
    // A picker dismissed back to the composer checks Auto's classifier
    // again, in the same key press: it must find the saved one, not ask
    // for a model, whose Esc would save Supervised.
    Step::SubmitText("/permissions"),
    Step::WaitText {
        text: "Permission mode · Type to search",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Permission mode · Type to search",
        timeout: SETTLE,
    },
    Step::AssertTextGone("select model for permission-classifier"),
    Step::AssertText("Auto ·"),
    Step::ExitCommand,
];

// Covers: `/permissions auto` with no classifier model asks for one first;
// Esc keeps the mode, and a pick turns Auto on and offers the screen model,
// whose Esc keeps the classifier model on the screen. Slash mode changes
// reject invalid input without replacing the active policy.
// Owner: interactive TUI
const PERMISSIONS_COMMAND_STEPS: &[Step] = &[
    Step::WaitText {
        text: "Bypass ·",
        timeout: STARTUP,
    },
    Step::SubmitText("/permissions auto"),
    Step::WaitText {
        text: "select model for permission-classifier",
        timeout: SETTLE,
    },
    Step::AssertText("Bypass ·"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "permission mode stays bypass",
        timeout: SETTLE,
    },
    Step::SubmitText("/permissions auto"),
    Step::WaitText {
        text: "select model for permission-classifier",
        timeout: SETTLE,
    },
    Step::TypeIntoField("gpt-5.5"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select permission screen model",
        timeout: SETTLE,
    },
    Step::AssertText("Same as classifier"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Select permission screen model",
        timeout: SETTLE,
    },
    Step::AssertText("Auto ·"),
    Step::SubmitText("/permissions plan"),
    Step::WaitText {
        text: "Plan ·",
        timeout: SETTLE,
    },
    Step::SubmitText("/permissions bypass extra"),
    Step::WaitText {
        text: "usage: /permissions",
        timeout: SETTLE,
    },
    Step::AssertText("Plan ·"),
    // The refused command stays in the message box.
    Step::AssertText("/permissions bypass extra"),
    Step::Key(Key::Ctrl('c')),
    Step::SubmitText("/permissions supervised"),
    Step::WaitText {
        text: "Supervised ·",
        timeout: SETTLE,
    },
    Step::SubmitText("/permissions allow_edits"),
    Step::WaitText {
        text: "Allow edits ·",
        timeout: SETTLE,
    },
    Step::SubmitText("/permissions bypass"),
    Step::WaitText {
        text: "Bypass ·",
        timeout: SETTLE,
    },
    // Bare `/permissions` picks among the modes the session offers, Auto
    // among them now that it has a classifier model.
    Step::SubmitText("/permissions"),
    Step::WaitText {
        text: "Permission mode · Type to search",
        timeout: SETTLE,
    },
    Step::AssertText("Auto"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Permission mode · Type to search",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

// Covers: launching with Auto and no classifier opens a blocking model picker;
// Esc falls back to Supervised so gated tools still ask a human.
// Owner: interactive TUI
pub(super) fn setup_auto_without_classifier(home: &crate::env::IsolatedHome) -> anyhow::Result<()> {
    std::fs::write(
        &home.config_path,
        r#"web_search.mode = "off"

[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"

[behavior]
permission_mode = "auto"
credential_store = "file"
"#,
    )?;
    Ok(())
}

fn setup_resumed_auto(home: &crate::env::IsolatedHome) -> anyhow::Result<()> {
    // `--continue` keys sessions by the resolved cwd, not macOS's /var alias.
    // Keep the plain Windows path rather than adding a verbatim prefix.
    let workspace = if cfg!(windows) {
        home.workspace.clone()
    } else {
        home.workspace.canonicalize()?
    };
    let path = session_commands::write_seed_session(
        home,
        &workspace,
        &workspace,
        "44444444-0000-4000-8000-000000000004",
        &["seed auto session"],
    )?;
    let transcript = std::fs::read_to_string(&path)?;
    let (header, body) = transcript
        .split_once('\n')
        .ok_or_else(|| anyhow::anyhow!("missing seed session header"))?;
    let mut header: serde_json::Value = serde_json::from_str(header)?;
    header["agent_id"] = "default".into();
    header["agent_fingerprint"] = "fixture".into();
    header["agent_prompt"] = serde_json::json!({"extend":""});
    std::fs::write(path, format!("{header}\n{body}"))?;
    setup_auto_without_classifier(home)
}

// Covers: Esc after another client supplies the missing model must not report or save Supervised.
// Owner: interactive TUI
pub(super) const AUTO_SAVED_DURING_SETUP: Scenario = Scenario::new(
    "auto_saved_during_setup",
    "Keep Auto when a classifier is saved while the startup picker is open",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "select model for permission-classifier",
            timeout: STARTUP,
        },
        Step::Custom(save_classifier_model),
        Step::Key(Key::Esc),
        Step::WaitTextGone {
            text: "select model for permission-classifier",
            timeout: SETTLE,
        },
        Step::AssertTextGone("permission mode set to supervised"),
        Step::AssertText("Auto ·"),
        Step::AssertText("/permissions auto"),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_args(&["--continue"])
.with_setup(setup_resumed_auto)
.with_env(OPENAI_KEY_ENV);

pub(super) const AUTO_PERMISSION_MODE_STARTUP_STEPS: &[Step] = &[
    Step::Phase("startup_opens_classifier_picker"),
    Step::WaitText {
        text: "select model for permission-classifier",
        timeout: STARTUP,
    },
    Step::AssertText("openai/gpt-5.5"),
    // Auto is already the configured mode; the picker blocks until a model is
    // chosen or the user backs out.
    Step::AssertText("Auto ·"),
    Step::Phase("escape_falls_back_to_supervised"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "permission mode set to supervised: no classifier model selected",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "Supervised ·",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) fn find_latest_session(
    home: &crate::env::IsolatedHome,
) -> anyhow::Result<(String, std::path::PathBuf)> {
    use std::fs;

    let root = home.home.join(".rho/sessions");
    let mut latest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                // Rewind journals are JSONL too and are often written last.
                if path.file_name().and_then(|name| name.to_str()) != Some("workspace-checkpoints")
                {
                    stack.push(path);
                }
                continue;
            }
            if path.file_name().and_then(|name| name.to_str()) != Some("session.jsonl")
                && path.extension().and_then(|ext| ext.to_str()) != Some("jsonl")
            {
                continue;
            }
            let modified = entry.metadata()?.modified()?;
            if latest
                .as_ref()
                .map(|(time, _)| modified > *time)
                .unwrap_or(true)
            {
                latest = Some((modified, path));
            }
        }
    }
    let path = latest
        .map(|(_, path)| path)
        .ok_or_else(|| anyhow::anyhow!("no session created during seed phase"))?;
    let header = fs::read_to_string(&path)?
        .lines()
        .next()
        .ok_or_else(|| anyhow::anyhow!("session file empty"))?
        .to_string();
    let value: serde_json::Value = serde_json::from_str(&header)?;
    let id = value
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("session header missing id"))?
        .to_string();
    Ok((id, path))
}
