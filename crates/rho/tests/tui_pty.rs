//! End-to-end Rho TUI scenarios driven through a PTY.
//!
//! These tests require a Unix PTY and a debug-built `rho` binary with the
//! fixture matrix (`RHO_TUI_TEST_MODE=matrix`).

#![cfg(unix)]

#[path = "support/acp_e2e.rs"]
mod acp_e2e;
#[path = "support/tui_pty_antigravity_runtime.rs"]
mod antigravity_runtime;
#[path = "support/tui_pty_attach_previews.rs"]
mod attach_previews;
#[path = "support/tui_pty_attach_view.rs"]
mod attach_view;
#[path = "support/tui_pty_bedrock_login.rs"]
mod bedrock_login;
#[path = "support/claude_e2e.rs"]
mod claude_e2e;
#[path = "support/tui_pty_claude_runtime.rs"]
mod claude_runtime;
#[path = "support/composer_unicode.rs"]
mod composer_unicode;
#[path = "support/tui_pty_devin_login.rs"]
mod devin_login;
#[path = "support/key_checking_provider.rs"]
mod key_checking_provider;
#[path = "support/tui_pty_login.rs"]
mod login;
#[path = "support/tui_pty_seen.rs"]
mod seen;
#[path = "support/seen_state.rs"]
mod seen_state;
#[path = "support/tui_pty_session_calls.rs"]
mod session_calls;
#[path = "support/tui_pty_session_engine.rs"]
mod session_engine;
#[path = "support/tui_pty_setup_failed_login.rs"]
mod setup_failed_login;
#[path = "support/tui_pty_setup_resume.rs"]
mod setup_resume;

use std::{fs, path::PathBuf, time::Duration};

use rho_tui_pty::{
    run_named, IsolatedHome, Key, PtyHarness, PtySize, RhoLaunchPlan, ScenarioRunner, WaitTimeout,
};

fn runner() -> ScenarioRunner {
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let artifacts = std::env::var_os("RHO_PTY_ARTIFACTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("rho-pty-test-artifacts"));
    ScenarioRunner::new(binary).with_artifacts(artifacts)
}

// Covers: rewind defaults on, restores before the turn, and respects explicit opt-out.
// Owner: interactive workspace rewind UX
#[test]
fn workspace_rewind() {
    for scenario in ["workspace_rewind", "workspace_rewind_off"] {
        assert_pass(scenario);
    }
}

fn assert_pass(name: &str) {
    let outcome = run_named(&runner(), name).expect("scenario runner error");
    assert!(
        outcome.passed,
        "scenario {name} failed:\n{}",
        outcome.message
    );
}

// Covers: a resumed session whose history its model cannot read hands off
// before the first prompt's turn, which the TUI follows and Esc cancels.
// Owner: interactive TUI (PTY).
#[test]
fn daemon_handoff_gate() {
    assert_pass("daemon_handoff_gate");
}

// Covers: a model switch and `/handoff` show as the handoff card, running,
// done with its summary behind Ctrl+O, and failed; after a switch the
// context meter agrees with `/context`; a switch during a turn says it hands
// off after the turn.
// Owner: interactive TUI (PTY).
#[test]
fn daemon_handoff() {
    assert_pass("daemon_handoff");
}

// Covers: a model switch that would hand the conversation off asks first,
// from `/model`, the picker, the pin cycle, and during a turn; Esc keeps
// the session on its model.
// Owner: interactive TUI (PTY).
#[test]
fn daemon_handoff_confirm() {
    assert_pass("daemon_handoff_confirm");
    assert_pass("daemon_handoff_confirm_launch");
}

// Covers: review a long plan and preserve approval feedback in model history.
// Owner: interactive UX (PTY).
#[test]
fn plan_exit_approve() {
    assert_pass("plan_exit_approve");
}

// Covers: reserved approval text in feedback must not grant permission or execute.
// Owner: interactive UX (PTY).
#[test]
fn plan_exit_keep_planning() {
    assert_pass("plan_exit_keep_planning");
}

// Covers: handoff from the idle completion driver must run before returning.
// Owner: interactive turn orchestration (PTY).
#[test]
fn plan_exit_idle_completion_driver() {
    assert_pass("plan_exit_idle_completion");
}

// Covers: a proposal turn failing after approval must discard intent, not execute.
// Owner: interactive UX (PTY).
#[test]
fn plan_exit_failed_turn() {
    assert_pass("plan_exit_failed_turn");
}

// Covers: an Alt+M press queued during the proposal turn must not discard approval.
// Owner: turn-end permission ordering (PTY).
#[test]
fn plan_exit_queued_cycle() {
    assert_pass("plan_exit_queued_cycle");
}

// Covers: debug startup and the first turn fit the Windows main-thread stack.
// Owner: process startup through the interactive TUI.
#[test]
fn smoke_startup_stream_exit() {
    #[cfg(target_os = "linux")]
    {
        let directory = tempfile::tempdir().unwrap();
        let wrapper = directory.path().join("rho-windows-stack");
        let binary = env!("CARGO_BIN_EXE_rho").replace('\'', "'\\''");
        // Linux normally gives main 8 MiB, hiding overflows of Windows' default
        // 1 MiB reserve. Limit only the exec'd Rho process, not the test runner.
        rho_tui_pty::write_program(
            &wrapper,
            &format!("#!/bin/sh\nulimit -s 1024 || exit\nexec '{binary}' \"$@\"\n"),
        );
        let runner = ScenarioRunner::new(wrapper)
            .with_artifacts(std::env::temp_dir().join("rho-pty-test-artifacts"));
        let outcome = run_named(&runner, "startup_stream_exit").expect("scenario runner error");
        assert!(
            outcome.passed,
            "Windows main-thread stack budget (1024 KiB): {}",
            outcome.message
        );
    }
    #[cfg(not(target_os = "linux"))]
    assert_pass("startup_stream_exit");
}

// Covers: /new must not discard the system prompt when storage is attached
// before the first turn, including the saved session subsequently resumed.
// Owner: interactive session lifecycle through provider requests.
#[test]
fn new_session_preserves_system_prompt() {
    assert_pass("new_session_system_prompt");
}

// Covers: single-line overlays keep long edits and masked carets visible across
// navigation and resize. Owner: interactive TUI.
#[test]
fn single_line_editor_keeps_insertion_point_visible() {
    assert_pass("line_editor_viewport");
}

// Covers: history and mouse geometry must not re-anchor setup's capped field
// viewport at the full terminal width. Owner: interactive TUI.
#[test]
fn setup_line_editor_keeps_its_capped_viewport() {
    assert_pass("setup_line_editor_viewport");
}

// Covers: native todos remain visible with status markers and overflow in Plan mode.
// Owner: interactive TUI tool lifecycle and checklist card.
#[test]
fn todo_card_shows_checklist_in_plan_mode() {
    assert_pass("todo_card");
}

// Covers: live nested updates, current-item focus, and new-session isolation.
// Owner: interactive task-progress UX.
#[test]
fn todo_progress_stays_current() {
    assert_pass("todo_progress");
}

// Covers: default and remapped permission shortcuts change the session policy
// without saving it, including wrapping and configured Auto.
// Owner: interactive permission shortcut through PTY
#[test]
fn permission_cycle_is_session_only() {
    for scenario in ["permission_cycle_idle", "permission_cycle_remapped"] {
        assert_pass(scenario);
    }
}

// Covers: Auto without a classifier model asks for one, from
// `/permissions auto` (then the screen model; Esc keeps the mode) and at
// startup (Esc falls back to Supervised); one saved behind the screen's back
// turns Auto on; `/permissions` switches the other modes and refuses bad
// input.
// Owner: interactive TUI as a daemon client
#[test]
fn auto_permission_mode_asks_for_a_classifier_model() {
    for scenario in [
        "permissions_command",
        "auto_permission_mode_startup",
        "permissions_auto_saved_classifier",
        "permissions_auto_choices",
        "auto_saved_during_setup",
    ] {
        assert_pass(scenario);
    }
}

// Covers: a home whose config.toml rho 2.x wrote starts, with its display
// and keybinding settings still applied and the original kept as a backup.
// Owner: interactive startup through PTY
#[test]
fn a_2x_config_starts_and_keeps_its_tui_settings() {
    assert_pass("config_2x_upgrade");
}

// Covers: the stderr notice of a 2.x config upgrade scrolls away under the
// TUI, so the first TUI after it shows the upgrade in its transcript, also
// when another rho process (here a non-TUI command, as the daemon would be)
// did the upgrade, and no later TUI shows it again.
// Owner: interactive startup through PTY
#[test]
fn a_2x_config_upgrade_shows_once_in_the_next_tui() {
    const NOTE: &str = "what changed in rho 3";
    let home = IsolatedHome::new().unwrap();
    fs::write(
        &home.config_path,
        "[model]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\nauth = \"api-key\"\n\n[display]\ntheme = \"nord\"\n\n[web_search]\nmode = \"off\"\n\n[behavior]\ncredential_store = \"file\"\n",
    )
    .unwrap();
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    // Upgrades the file, as every rho process does first; exits 1 since no
    // daemon runs.
    let status = home
        .command(&binary)
        .args(["daemon", "status"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&status.stderr);
    assert!(
        stderr.contains("config.toml.2x.bak"),
        "the non-TUI process did not upgrade the config: {stderr}"
    );
    let plan = RhoLaunchPlan::matrix(
        &binary,
        &home,
        PtySize {
            rows: 30,
            cols: 120,
        },
    )
    .with_env("OPENAI_API_KEY", "fixture-openai-key");

    let mut first = PtyHarness::spawn_named(&plan, "config_2x_note_first").unwrap();
    first
        .wait_for_text(NOTE, WaitTimeout::secs(20, "the upgrade note"))
        .unwrap();
    assert_eq!(first.quit_with_exit_command().unwrap(), 0);

    let mut second = PtyHarness::spawn_named(&plan, "config_2x_note_second").unwrap();
    // The note is in the transcript before the first frame, which draws the
    // header with it.
    second
        .wait_for_text("rho  v", WaitTimeout::secs(20, "startup"))
        .unwrap();
    assert!(
        !second.screen().contents().contains(NOTE),
        "the upgrade note showed again"
    );
    assert_eq!(second.quit_with_exit_command().unwrap(), 0);
}

// Covers: repeated presses queue from the pending mode, not the active mode,
// and cancellation applies the last queued policy before the next idle press.
// Owner: interactive queued permission shortcut through PTY
#[test]
fn permission_cycle_queues_until_turn_end() {
    assert_pass("permission_cycle_queued");
}

// Covers: menu and shortcut share a saved streaming preference during a turn.
// Owner: interactive TUI
#[test]
fn streaming_controls_persist_during_turn() {
    assert_pass("streaming_controls");
}

// Covers: an unfocused terminal gets OSC 9, naming the session, for an approval
// and for how a turn ended, unless the user stopped it. Owner: interactive TUI event loop.
#[test]
fn unfocused_terminal_is_notified() {
    assert_pass("turn_notifications");
}

// Covers: Ctrl+R searches prompt history and recalls into the composer.
// Owner: interactive TUI composer.
#[test]
fn ctrl_r_recalls_prompt_from_history_search() {
    assert_pass("prompt_history_search");
}

// Covers: a paste in the same terminal read as Esc stays one paste.
// Owner: interactive TUI terminal input.
#[test]
fn paste_in_the_same_read_as_esc_is_one_paste() {
    assert_pass("paste_after_esc");
}

// Covers: vim editing mode, its mode indicator, and composer undo.
// Owner: interactive TUI composer.
#[test]
fn vim_mode_edits_and_undoes_in_the_composer() {
    assert_pass("composer_vim");
}

// Covers: project and global memories append locally, preserve prior instructions,
// and do not start a model turn; an ordinary prompt still works afterwards.
// Owner: interactive TUI command lifecycle and filesystem effects.
#[test]
fn remember_appends_instructions_without_model_turn() {
    assert_pass("remember_instruction");
}

// Covers: in a folder of worktrees made for another folder, whose AGENTS.md
// applies there, `/remember` says so and writes none; `/remember global`
// still works. Otherwise it reports an instruction as saved that no later
// session reads, in a file that keeps the folder from cleanup.
// Owner: interactive TUI command lifecycle and filesystem effects.
#[test]
fn remember_refuses_where_another_folders_instructions_apply() {
    assert_pass("remember_refused");
}

// Covers: model-scoped prompt switches are visible and invalid files do not
// interrupt the interactive session. Owner: interactive TUI lifecycle.
#[test]
fn model_prompt_switch_and_invalid_file_recovery() {
    for scenario in [
        "model_prompt_switch",
        "model_prompt_before_first_prompt",
        "model_prompt_broken_for_config_model",
    ] {
        assert_pass(scenario);
    }
}

// Covers: /init must target the root, /new must reload it without changing the
// current cache early, and /resume of another session must re-read later edits.
// Owner: interactive TUI onboarding and session lifecycle.
#[test]
fn init_writes_project_instructions_and_new_reloads_them() {
    assert_pass("init_command");
}

// Covers: /init must use the live editor at the git root and preserve unrelated
// guidance; /new must load the addition without changing the cached session early.
// Owner: interactive TUI onboarding and session lifecycle.
#[test]
fn init_preserves_existing_root_instructions_and_new_reloads_additions() {
    assert_pass("init_existing");
}

// Covers: a session signed out of its provider says so and routes a prompt
// to the login picker, holding it.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_signed_out_session_routes_a_prompt_to_login() {
    assert_pass("daemon_signed_out_setup_state");
}

// Covers: Plan must reject /init before writing project instructions.
// Owner: interactive TUI permission gating.
#[test]
fn init_refuses_plan_permission_mode() {
    assert_pass("init_plan");
}

// Covers: /new must not strand new child results behind the previous session ID.
// Owner: interactive TUI session lifecycle and automatic completion delivery.
#[test]
fn subagent_completion_after_new() {
    assert_pass("subagent_completion_after_new");
}

// Covers: messages for same-role agents retain their task identity and expandable body.
// Owner: interactive TUI
#[test]
fn agent_messages_keep_task_identity_and_expand_details() {
    assert_pass("agent_messages");
}

// Covers: parent messages must become child attach cards only after application,
// with their bodies and expandable delivery details preserved on reattach.
// Owner: interactive TUI
#[test]
fn parent_messages_appear_in_child_attach() {
    assert_pass("attach_parent_message");
}

// Covers: --prompt must start the first turn without typing Enter.
// Owner: interactive TUI
#[test]
fn smoke_startup_prompt_stream_exit() {
    assert_pass("startup_prompt_stream_exit");
}

// Covers: a shell child that grabs the terminal foreground suspends the TUI.
// Owner: interactive lifecycle and child process isolation.
#[test]
fn shell_keeps_terminal() {
    assert_pass("shell_keeps_terminal");
}

// Covers: unsaved conversations never persist, including after /new and exit.
// Owner: interactive session lifecycle and filesystem effects.
#[test]
fn no_save_session() {
    assert_pass("no_save_session");
}

// Covers: an agent's session secret ask shows masked, never echoes what is
// typed, gives the value to the next command, and masks it in its output.
// Owner: interactive secret ask (PTY).
#[test]
fn request_secret_masks_the_value_and_gives_it_to_commands() {
    assert_pass("request_secret");
}

// Covers: /mcp must open and report in-flight servers while connect is still running.
// Owner: interactive TUI
#[test]
fn mcp_connecting_keeps_the_session_inspectable() {
    assert_pass("mcp_connecting");
}

// Covers: a turn held during MCP connect must start on its own once the
// servers settle, without a second Enter.
// Owner: interactive TUI
#[test]
fn mcp_connect_release_starts_the_held_turn() {
    assert_pass("mcp_connect_release");
}

// Covers: a first turn held during MCP connect is not lost with its session,
// which was never saved: the next new session has it in the message box.
// Owner: interactive TUI
#[test]
fn mcp_hold_leave_gives_the_prompt_to_the_next_session() {
    assert_pass("mcp_hold_leave");
}

// Covers: esc must return a turn held during MCP connect to the composer.
// Owner: interactive TUI
#[test]
fn mcp_hold_take_back_returns_the_prompt() {
    assert_pass("mcp_hold_take_back");
}

// Covers: `/mcp reload` restarts the failed server, leaves the disabled one
// off, reopens the inventory, and says what it started.
// Owner: interactive TUI as a daemon client (#2105)
#[test]
fn mcp_reload_restarts_a_failed_server() {
    assert_pass("mcp_reload");
}

// Covers: a prompt template written while rho runs is offered and runs
// without a restart: a submit of a name the session's list lacks waits for
// the daemon to read the files again, and is refused while none holds it.
// Owner: interactive TUI as a daemon client (#2470)
#[test]
fn prompt_templates_reload_while_rho_runs() {
    assert_pass("prompt_template_hot_reload");
}

// Covers: a command sent during a turn stays in the message box, neither
// steered nor queued, and runs once the person sends it afterwards; one that
// only opens something here opens with either key.
// Owner: interactive TUI as a daemon client
#[test]
fn commands_sent_during_a_turn_stay_in_the_message_box() {
    assert_pass("command_during_turn");
}

// Covers: a resource picked from `@` reaches the model as an attachment,
// and an MCP prompt command's argument completes from its server. Both come
// from the daemon session's servers: a TUI that reads only servers of its
// own offers neither.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn mcp_resources_and_prompt_arguments_reach_the_composer() {
    assert_pass("mcp_composer");
}

// Covers: `/mcp` marks the tools a person chooses as only reading, and takes
// a mark back, in the daemon's config: nothing is marked by opening the page
// or by the server's own hints, and it all works during a turn.
// Owner: interactive TUI as a daemon client
#[cfg(unix)]
#[test]
fn mcp_marks_only_the_tools_a_person_chooses() {
    assert_pass("daemon_mcp_marks");
}

// Covers: a daemon session whose only tool sources are OpenAPI sources
// lists no connecting MCP server, so a TUI that reads loading from the
// servers alone sends a prompt during the load and waits on the daemon with
// the keyboard dead. The turn must be held, come back on Esc, and start
// once the load ends.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_openapi_load_holds_a_turn_as_mcp_connect_does() {
    for scenario in [
        "daemon_openapi_hold_take_back",
        "daemon_openapi_load_release",
    ] {
        assert_pass(scenario);
    }
}

#[test]
fn smoke_cancel_and_resubmit() {
    assert_pass("cancel_and_resubmit");
}

#[test]
fn smoke_type_during_stream() {
    assert_pass("type_during_stream");
}

// Covers: applied steering must appear as a transcript user message
// Owner: interactive TUI
#[test]
fn applied_steering_appears_as_transcript_user_message() {
    assert_pass("steer_appears_in_transcript");
}

// Covers: an image and a file attached during a turn must reach the model with
// the steer, not be dropped
// Owner: interactive TUI
#[test]
fn steer_carries_attachments() {
    assert_pass("steer_carries_attachments");
}

// Covers: Esc must restore a pending steer's attachments to the composer with its text
// Owner: interactive TUI
#[test]
fn cancelled_steer_keeps_attachments() {
    assert_pass("cancelled_steer_keeps_attachments");
}

// Covers: Esc put a steer the model already took back in the composer, though
// it stays in the conversation, so it was easily sent twice
// Owner: interactive TUI
#[test]
fn cancel_keeps_delivered_steer() {
    assert_pass("cancel_keeps_delivered_steer");
}

// Covers: a TUI stopped past what the daemon buffers sent a steer the turn had
// read again, as a new message
// Owner: interactive TUI as a daemon client
#[cfg(unix)]
#[test]
fn steer_read_while_the_tui_was_stopped_is_not_sent_again() {
    assert_pass("steer_after_reset");
}

// Covers: Alt+Enter and Ctrl+Enter must queue follow-ups during a turn, not steers
// Owner: interactive TUI
#[test]
fn queue_follow_up_during_turn() {
    assert_pass("queue_follow_up_during_turn");
}

// Covers: /compact must keep the composer usable so typed keys are not dropped.
// Owner: interactive TUI
#[test]
fn type_during_compact() {
    assert_pass("type_during_compact");
}

// Covers: Enter during /compact queues a message that starts once the compaction ended.
// Owner: interactive TUI
#[test]
fn submit_during_compact() {
    assert_pass("submit_during_compact");
}

// Covers: a completed /compact shows its card with the token reduction and
// nothing else, says the context compacted, and leaves the context meter
// agreeing with `/context`.
// Owner: interactive TUI
#[test]
fn compact_completes() {
    assert_pass("compact_completes");
}

// Covers: a compaction that moves the session to its agent's edited
// instructions says so below its card, and the next one, with nothing to
// move to, does not.
// Owner: interactive TUI
#[test]
fn compact_updates_instructions() {
    assert_pass("compact_updates_instructions");
}

// Covers: idle usage calibration must survive into the next prompt's visible
// auto-compaction, including fresh provider usage after a real session resume.
// Owner: interactive TUI lifecycle, not SDK estimation policy.
#[test]
fn calibrated_context_auto_compacts_after_idle_and_resume() {
    assert_pass("calibrated_context_auto_compact");
}

#[test]
fn smoke_resize_during_stream() {
    assert_pass("resize_during_stream");
}

#[test]
fn smoke_scroll_during_stream() {
    assert_pass("scroll_during_stream");
}

#[test]
fn smoke_terminal_restoration() {
    assert_pass("terminal_restoration");
}

// Covers: minimal mode keeps the transcript in native scrollback, once and in
// order, through a resize and after exit, without the alternate screen.
// Owner: interactive TUI
#[test]
fn smoke_minimal_mode() {
    assert_pass("minimal_mode");
}

// Covers: an interactive workflow must use its own resizable screen, show typed parallel and
// exclusive node states, keep log lines off that screen, and restore the terminal after a
// durable completion.
// Owner: interactive TUI
#[test]
fn workflow_run_uses_separate_terminal_mode() {
    assert_pass("workflow_run_interactive");
}

// Covers: terminal cancellation must reach durable resumable state, and resume must not rerun a
// node that already succeeded.
// Owner: interactive TUI
#[test]
fn workflow_cancel_then_resume_preserves_completed_nodes() {
    assert_pass("workflow_cancel_resume");
}

// Covers: retrying a failed hub launch reuses the ready run; watch never starts it.
// Owner: interactive workflow hub recovery.
// Requires the verified-handle workflow command adapter; other platforms fail closed.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn workflow_hub_retries_planned_run() {
    assert_pass("workflow_hub_planned_retry");
}

// Covers: runs and plans saved before Rho 2.15 are listed but not opened, and
// Delete, then Enter, removes each from its filtered workflow list.
// Owner: workflow hub UX.
#[test]
fn workflow_hub_explains_and_deletes_unsupported_records() {
    assert_pass("workflow_hub_unsupported_records");
}

// Covers: pasting an absolute document path must attach extracted text instead of parsing it as a
// slash command.
// Owner: interactive TUI
#[test]
fn absolute_document_path_paste_attaches_and_submits_text() {
    assert_pass("document_attachment");
}

#[test]
fn edit_diff_streams_and_survives_cancellation() {
    assert_pass("edit_diff");
}

// Covers: write content updates before the incomplete call can execute.
// Owner: interactive TUI
#[test]
fn write_input_stream() {
    assert_pass("write_input_stream");
}

// Covers: enabling fast mode must update the persistent model indicator without a restart.
// Owner: interactive TUI
#[test]
fn fast_mode_appears_beside_the_active_model() {
    let home = IsolatedHome::new().unwrap();
    fs::write(
        &home.config_path,
        r#"web_search.mode = "off"

[model]
provider = "openai-codex"
model = "gpt-5.6-sol"
auth = "codex"

[behavior]
credential_store = "file"
"#,
    )
    .unwrap();
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let plan = RhoLaunchPlan::matrix(
        binary,
        &home,
        PtySize {
            rows: 28,
            cols: 100,
        },
    );
    let mut harness = PtyHarness::spawn_named(&plan, "fast_mode_statusline").unwrap();
    harness
        .wait_for_text("gpt-5.6-sol", WaitTimeout::secs(20, "startup"))
        .unwrap();

    harness.submit_text("/fast on").unwrap();
    harness
        .wait_for_text(
            "gpt-5.6-sol (fast)",
            WaitTimeout::secs(10, "fast mode statusline"),
        )
        .unwrap();
    assert_eq!(harness.quit_with_exit_command().unwrap(), 0);
}

#[test]
fn first_launch_walks_the_full_screen_setup() {
    assert_pass("first_run_setup");
}

// Covers: minimal mode keeps the session header on screen after setup hands
// off, rather than pushing it to scrollback under setup's screen.
// Owner: interactive TUI minimal mode
#[test]
fn minimal_first_launch_shows_the_session_after_setup() {
    assert_pass("first_run_setup_minimal");
}

#[test]
fn first_launch_offers_decision_hosts_only_in_general_login() {
    assert_pass("first_run_decision_host");
}

// Covers: on a machine that can list models but never chose one, setup opens
// at its model step, and the model chosen there is saved to config.toml, so
// every new session and the next launch run on it.
// Owner: interactive setup
#[test]
fn first_launch_setup_saves_the_model_it_chose() {
    let home = IsolatedHome::new().unwrap();
    fs::write(
        &home.config_path,
        "web_search.mode = \"off\"\n\n[behavior]\ncredential_store = \"file\"\n",
    )
    .unwrap();
    let plan = RhoLaunchPlan::matrix(
        PathBuf::from(env!("CARGO_BIN_EXE_rho")),
        &home,
        PtySize {
            rows: 28,
            cols: 100,
        },
    )
    .with_env("OPENAI_API_KEY", "sk-test-matrix");
    let mut harness = PtyHarness::spawn_named(&plan, "first_launch_saves_model").unwrap();
    harness
        .wait_for_text("select model", WaitTimeout::secs(20, "setup model step"))
        .unwrap();
    harness.inject_key(&Key::Enter).unwrap();
    harness
        .wait_for_text("Type a message", WaitTimeout::secs(20, "hand-off"))
        .unwrap();
    // Read while the TUI runs, so a save it has yet to send still lands.
    let saved_model = || {
        let saved: toml::Table = fs::read_to_string(&home.config_path).ok()?.parse().ok()?;
        let model = saved.get("model")?.as_table()?;
        Some((
            model.get("provider")?.as_str()?.to_owned(),
            model.get("model")?.as_str()?.to_owned(),
        ))
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut saved = saved_model();
    while saved.is_none() && std::time::Instant::now() < deadline {
        // timing-ok: poll interval of a 10 s tripwire wait for the saved model
        std::thread::sleep(Duration::from_millis(50));
        saved = saved_model();
    }
    assert_eq!(saved, Some(("openai".into(), "gpt-5.5".into())));
    assert_eq!(harness.quit_with_exit_command().unwrap(), 0);
}

#[test]
fn first_launch_setup_can_be_skipped_into_a_session() {
    assert_pass("first_run_setup_skipped");
}

#[test]
fn signed_out_session_offers_login_from_header_statusline_and_prompt() {
    assert_pass("signed_out_setup_state");
}

// Covers: /info must open a single-pane overlay, copy with c and a drag,
// keep a narrow field readable, and Esc must dismiss it instead of leaving
// a transcript block.
// Owner: interactive TUI
#[test]
fn runtime_info_reflows_after_narrow_resize() {
    assert_pass("runtime_info");
}

// Covers: /context must attribute a tool turn's output to that tool, keep its
// right-aligned columns inside the panel, report free space against the window,
// stay readable after a narrow resize, and dismiss without a transcript block.
// Owner: interactive TUI
#[test]
fn context_overlay_attributes_sources_and_dismisses() {
    assert_pass("context_overlay");
}

// Covers: /limits must open a single-pane overlay and Esc must return to the session.
// Owner: interactive TUI
#[test]
fn limits_overlay_opens_and_dismisses() {
    assert_pass("limits_overlay");
}

// Covers: a default Enter must not approve executable code, and an edited
// extension must show its old permissions and still permit revocation.
// Owner: the terminal's extension approval flow.
#[test]
fn extensions_review_and_revoke() {
    assert_pass("extensions");
}

// Covers: accepting the default must not install or remove a copy, and an
// explicit add must leave it off. Owner: the terminal's managed-copy flow.
#[test]
fn extension_install_and_remove() {
    assert_pass("extension_install");
}

// Covers: an update must show changed permissions before confirmation, default
// to cancel, and leave an off extension off. Owner: the terminal update flow.
#[test]
fn extension_update_review() {
    assert_pass("extension_update");
}

// Covers: editing a disabled extension must not grant access, lose selection
// between saves, or leave a bad override impossible to reset.
// Owner: the interactive extension settings editor.
#[test]
fn extension_settings_edit_and_reset() {
    assert_pass("extension_settings");
}

// Covers: /doctor must open a single-pane dashboard immediately and Esc must
// return to the session.
// Owner: interactive TUI
#[test]
fn doctor_overlay_opens_and_dismisses() {
    assert_pass("doctor_overlay");
}

// Covers: the /doctor MCP row reports the session's servers, and the daemon
// session's servers rather than those of a client whose config differs.
// Owner: interactive TUI (#1685)
#[test]
fn doctor_reports_the_session_mcp_servers() {
    assert_pass("doctor_mcp");
    #[cfg(unix)]
    assert_pass("daemon_doctor_mcp");
}

// Covers: /hooks must open a single-pane overlay with the spawn contract, and
// Esc must dismiss it instead of leaving a transcript notice; /hooks reloads
// a hooks file edited mid-session, which reading the report alone does not.
// Owner: interactive TUI
#[test]
fn hooks_overlay_shows_contract_and_dismisses() {
    assert_pass("hooks_contract");
}

// Covers: an observing hook that fails must show why in /hooks, which is the
// only place it shows, and read as past once the hook ran without failing.
// Owner: interactive TUI
#[test]
fn hooks_overlay_shows_a_hooks_latest_failure() {
    assert_pass("hook_failure");
}

// Covers: a wrong entry that blocks tools is said before the first prompt,
// with a warning that stays after a turn and goes once `/hooks` loads the
// corrected file.
// Owner: interactive TUI
#[cfg(unix)]
#[test]
fn a_missing_hook_is_warned_of_until_it_loads() {
    assert_pass("missing_hook");
}

// Covers: `/hooks` and `/config` turn on the trust in projects' hooks, which
// runs their commands outside the sandbox, only with the answer that says
// so: no paste and no number of Enters gives it. A session opened after that
// loads the project's hooks, and stopping asks nothing.
// Owner: interactive TUI
#[cfg(unix)]
#[test]
fn projects_hooks_are_trusted_only_by_the_answer_that_says_so() {
    assert_pass("hooks_trust");
}

// Covers: an agent file that cannot load is listed in /agents with its reason
// and never reported in the transcript, however often /agents opens.
// Owner: interactive TUI
#[test]
fn agents_picker_lists_a_skipped_file_with_its_reason() {
    assert_pass("invalid_user_agent");
}

// Covers: fragile interactive surfaces from issue #711. One test per scenario
// so the harness runs them in parallel.
// Owner: interactive TUI
#[test]
fn markdown_headings() {
    assert_pass("markdown_headings");
}

// Covers: exact-width fenced-code rendering must retain the combining accent.
// Owner: interactive TUI.
#[test]
fn code_wrap_grapheme() {
    assert_pass("code_wrap_grapheme");
}

// Covers: transcript paths naming workspace files are drawn as OSC 8 links.
// Owner: interactive TUI.
#[test]
fn transcript_path_links() {
    assert_pass("transcript_path_links");
}

// Covers: `icons = "nerd"` draws file-type icons before linked paths, and a
// drag copies the path without its icon.
// Owner: interactive TUI.
#[test]
fn path_icons_nerd() {
    assert_pass("path_icons_nerd");
}

// Covers: `icons = "plain"` draws no icons, even in Ghostty.
// Owner: interactive TUI.
#[test]
fn path_icons_plain() {
    assert_pass("path_icons_plain");
}

// Covers: `icons = "auto"` draws icons when XTVERSION names kitty 0.36.
// Owner: interactive TUI.
#[test]
fn path_icons_auto() {
    assert_pass("path_icons_auto");
}

// Covers: minimal mode draws no icons, even with `icons = "nerd"`.
// Owner: interactive TUI (minimal mode).
#[test]
fn path_icons_minimal() {
    assert_pass("path_icons_minimal");
}

#[test]
fn streaming_markdown_stability() {
    assert_pass("streaming_markdown_stability");
}

#[test]
fn side_btw() {
    assert_pass("side_btw");
}

#[test]
fn side_during_turn() {
    assert_pass("side_during_turn");
}

#[test]
fn spinner_activity_anchor() {
    assert_pass("spinner_activity_anchor");
}

#[test]
fn spinner_activity_jump_rail() {
    assert_pass("spinner_activity_jump_rail");
}

#[test]
fn file_path_autocomplete() {
    assert_pass("file_path_autocomplete");
}

// Covers: tab-completing a slash command must not turn a plain Enter into the
// first argument choice; the bare command runs as typed.
// Owner: interactive TUI
#[test]
fn tab_completion_keeps_enter_on_the_bare_command() {
    assert_pass("tab_complete_enter_bare_command");
}

// Covers: the palette leaves the orchestration-only `/agent:<id>` out of its
// suggestions and Tab completion, and the command still runs when typed.
// Owner: interactive TUI
#[test]
fn agent_commands_run_when_typed_but_are_not_suggested() {
    assert_pass("agent_command_unsuggested");
}

// Covers: a saved advisor mode with no model warns instead of claiming to run.
// Owner: interactive TUI
#[test]
fn advisor_missing_model() {
    assert_pass("advisor_missing_model");
}

// Covers: the advisor's answer comes back to the executor without ending the
// turn on failure.
// Owner: interactive TUI
#[test]
fn advisor_review() {
    assert_pass("advisor_review");
}

#[test]
fn mermaid_flowchart_survives_narrow_and_restored_panes() {
    assert_pass("mermaid_flowchart_resize");
}

// Covers: a bare /skill command loads the skill before the model responds, and
// the loaded SKILL.md stays behind a collapsed card until Ctrl+O expands it;
// an unknown skill is reported as an unknown command, and a command Rho 3
// removed says so.
// Owner: interactive TUI
#[test]
fn bare_skill_command_starts_a_model_turn() {
    // The fixture model echoes only the final instruction line, so this line
    // can appear on screen only inside the expanded skill card.
    const EXPANDED_ONLY: &str = "Skill detail shown only in the expanded card.";
    let home = IsolatedHome::new().unwrap();
    let skill_dir = home.workspace.join(".agents/skills/test-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        format!("---\nname: test-skill\ndescription: Test skill invocation\ndisable-model-invocation: true\n---\n{EXPANDED_ONLY}\n\nFollow the unique bare skill instruction.\n"),
    )
    .unwrap();
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    // Tall enough that the expanded card and the reply both fit on screen.
    let plan = RhoLaunchPlan::matrix(
        binary,
        &home,
        PtySize {
            rows: 40,
            cols: 100,
        },
    );
    let mut harness = PtyHarness::spawn_named(&plan, "bare_skill_command").unwrap();

    harness
        .wait_for_text("gpt-5.5", WaitTimeout::secs(20, "startup"))
        .unwrap();
    harness.submit_text("/skill:missing-skill").unwrap();
    harness
        .wait_for_text(
            "unknown command '/skill:missing-skill'",
            WaitTimeout::secs(10, "unknown skill"),
        )
        .unwrap();
    // It stays in the composer, so clear it.
    harness.inject_key(&Key::Ctrl('c')).unwrap();
    harness.submit_text("/goal ship it").unwrap();
    harness
        .wait_for_text(
            "/goal was removed in Rho 3",
            WaitTimeout::secs(10, "removed command"),
        )
        .unwrap();
    harness.inject_key(&Key::Ctrl('c')).unwrap();
    harness.submit_text("/skill:test-skill").unwrap();
    harness
        .wait_for_text(
            "skill command loaded before model response: Follow the unique bare skill instruction.",
            WaitTimeout::secs(20, "skill response"),
        )
        .unwrap();
    let screen = harness.screen().contents();
    assert!(
        screen.contains("skill(test-skill)") && !screen.contains(EXPANDED_ONLY),
        "skill card should be collapsed after loading:\n{screen}"
    );

    harness.inject_key(&Key::Ctrl('o')).unwrap();
    harness
        .wait_for_text(EXPANDED_ONLY, WaitTimeout::secs(10, "expanded skill card"))
        .unwrap();
    harness.inject_key(&Key::Ctrl('o')).unwrap();
    harness
        .wait_for_text_gone(EXPANDED_ONLY, WaitTimeout::secs(10, "collapsed skill card"))
        .unwrap();

    assert_eq!(harness.quit_with_exit_command().unwrap(), 0);
}

// Covers: `$` completes a skill mention in the composer, and a prompt that
// mentions two skills loads both as one host batch before the model responds.
// Owner: interactive TUI
#[test]
fn skill_mentions_complete_and_load_in_one_batch() {
    let home = IsolatedHome::new().unwrap();
    for name in ["alpha", "beta"] {
        let skill_dir = home.workspace.join(".agents/skills").join(name);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: The {name} mention skill\n---\nFollow {name}.\n"
            ),
        )
        .unwrap();
    }
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let plan = RhoLaunchPlan::matrix(
        binary,
        &home,
        PtySize {
            rows: 40,
            cols: 100,
        },
    );
    let mut harness = PtyHarness::spawn_named(&plan, "skill_mentions").unwrap();

    harness
        .wait_for_text("gpt-5.5", WaitTimeout::secs(20, "startup"))
        .unwrap();
    harness.type_text("use $al").unwrap();
    harness
        .wait_for_text(
            "The alpha mention skill",
            WaitTimeout::secs(10, "skill mention palette"),
        )
        .unwrap();
    harness.inject_key(&Key::Tab).unwrap();
    harness.paste("and $beta").unwrap();
    harness
        .wait_for_text(
            "use $alpha and $beta",
            WaitTimeout::secs(10, "completed mention"),
        )
        .unwrap();
    harness.inject_key(&Key::Enter).unwrap();
    harness
        .wait_for_text(
            "skill command loaded before model response: Follow alpha.",
            WaitTimeout::secs(20, "skill response"),
        )
        .unwrap();
    let screen = harness.screen().contents();
    assert!(
        screen.contains("skill(alpha)") && screen.contains("skill(beta)"),
        "both mentioned skills should load before the reply:\n{screen}"
    );

    assert_eq!(harness.quit_with_exit_command().unwrap(), 0);
}

// Covers: /skill says why it cannot run for an agent without the skill tool.
// Owner: interactive TUI
#[test]
fn skill_command_reports_when_skill_tool_is_disabled() {
    let home = IsolatedHome::new().unwrap();
    let skill_dir = home.workspace.join(".agents/skills/test-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: test-skill\ndescription: Test skill invocation\n---\nFollow the skill.\n",
    )
    .unwrap();
    let binary = PathBuf::from(env!("CARGO_BIN_EXE_rho"));
    let plan = RhoLaunchPlan::matrix(
        binary,
        &home,
        PtySize {
            rows: 28,
            cols: 100,
        },
    )
    .with_arg("--no-tools");
    let mut harness = PtyHarness::spawn_named(&plan, "disabled_skill_command").unwrap();

    harness
        .wait_for_text("gpt-5.5", WaitTimeout::secs(20, "startup"))
        .unwrap();
    harness.submit_text("/skill:test-skill").unwrap();
    harness
        .wait_for_text(
            "skill commands are unavailable because the active agent has no skill tool",
            WaitTimeout::secs(10, "skill unavailable"),
        )
        .unwrap();

    assert_eq!(harness.quit_with_exit_command().unwrap(), 0);
}

// Covers: full prompt expansion survives streaming and launch while collapsed
// receipts and finished errors remain visible above the retained prompt.
// Owner: interactive UX; the scenario holds each intermediate phase explicitly.
#[test]
fn agent_prompt_streaming_preserves_expansion_and_collapsed_results() {
    assert_pass("agent_prompt_streaming");
}

#[test]
fn background_agent_completion_is_delivered_after_turn_end() {
    assert_pass("background_agent_auto_delivery");
}

#[test]
fn subagent_rail_mouse_activation_uses_release_and_survives_refresh() {
    assert_pass("subagent_rail_mouse");
}

#[test]
fn a_followed_up_subagent_is_back_on_the_rail() {
    assert_pass("subagent_follow_up_rail");
}

// Covers: a session the session started is on the agent rail, counts among
// its agents, and a click on its row follows it.
// Owner: daemon agent rail.
#[test]
fn a_started_session_is_on_the_agent_rail_and_a_click_follows_it() {
    assert_pass("started_session_rail");
}

// Covers: a session followed while its turn waits for a slot says it is
// queued. Owner: interactive TUI as a daemon client
#[test]
fn a_followed_session_waiting_for_a_slot_says_queued() {
    assert_pass("queued_session");
}

// Covers: a question a started session's parent left unanswered is the
// user's: its rail row needs input, and following it asks and notifies the
// user.
// Owner: daemon wake for started sessions, as the TUI shows it.
#[test]
fn a_question_the_parent_left_unanswered_goes_to_the_user() {
    assert_pass("started_session_question_goes_to_user");
}

// Covers: `/attach` lists a session the session started, and Enter on it
// follows that session.
// Owner: attach picker, as a daemon client.
#[test]
fn attach_lists_a_started_session_and_enter_follows_it() {
    assert_pass("attach_started_session");
}

// Covers: /attach must open a full-screen picker of running subagents by role.
// Owner: interactive TUI
#[test]
fn attach_opens_a_picker_of_running_subagents() {
    assert_pass("attach_picker");
}

// Covers: /attach must swap the main TUI into a live in-place attach view
// and keep typed keys out of the hidden composer.
// Owner: interactive TUI
#[test]
fn attach_opens_an_in_place_view_and_returns_to_the_composer() {
    assert_pass("attach_view_from_command");
}

// Covers: Tab must cycle between running subagents without leaving attach.
// Owner: interactive TUI
#[test]
fn attach_view_cycles_between_running_subagents() {
    assert_pass("attach_view_cycle");
}

// Covers: a parent approval arriving mid-attach must badge, not yank, and
// must not resolve on y until the user returns.
// Owner: interactive TUI
#[test]
fn attach_view_badges_a_parent_approval_until_return() {
    assert_pass("attach_view_parent_approval");
}

// Covers: a Ctrl-C armed mid-turn (leaving attach) still quits after the turn ends, and restores the terminal.
// Owner: interactive TUI
#[test]
fn attach_view_quit_restores_the_terminal() {
    assert_pass("attach_view_quit_restores");
}

// Covers: a started process must stay on the activity rail after the turn ends.
// Owner: interactive TUI
#[test]
fn process_rail_stays_visible_after_turn_ends() {
    assert_pass("process_rail");
}

// Covers: the activity line stops spinning once a service ended and nothing
// runs. Owner: interactive TUI
#[test]
fn process_rail_does_not_spin_over_an_ended_service() {
    assert_pass("ended_service_rail");
}

// Covers: background work is listed, read, and stopped from the keyboard, and
// quitting says what still runs. Owner: interactive TUI
#[test]
fn background_work_is_reached_from_the_keyboard() {
    assert_pass("background_work");
}

// Covers: a trigger an agent adds shows in the transcript, and is paused and
// deleted, once confirmed, from the keyboard. Owner: interactive TUI
#[test]
fn triggers_are_paused_and_deleted_from_their_list() {
    assert_pass("triggers");
}

// Covers: clicking a process rail row opens peek and q returns to the composer.
// Owner: interactive TUI
#[test]
fn process_rail_click_opens_peek_and_q_returns() {
    assert_pass("process_rail_peek");
}

// Covers: picking one of several bots must open that chat on the same terminal.
// Owner: interactive TUI
#[cfg(unix)]
#[test]
fn bot_picker_opens_the_chosen_chat() {
    assert_pass("bot_pick");
}

// Covers: a settings edit must return to the targeted bot with its new value.
// Owner: interactive TUI
#[cfg(unix)]
#[test]
fn bot_settings_shows_the_saved_face() {
    assert_pass("bot_settings");
}

// Covers: a reaction should stay with the user's message through a resize.
// Owner: interactive TUI
#[cfg(unix)]
#[test]
fn bot_chat_keeps_the_reaction_under_the_message() {
    assert_pass("bot_chat_reaction");
}

// Covers: the bot's own notes stay out of the plain view of its chat, and its
// unsent answer to the person shows there
// Owner: interactive TUI
#[cfg(unix)]
#[test]
fn bot_chat_shows_unsent_text_only_of_the_persons_turns() {
    assert_pass("bot_chat_silent_turns");
}

// Covers: a waiting `ui` call's surface draws under its card and takes the
// keyboard; a field, a checkbox, a choice and a slider edited from the
// keyboard reach the model with the pressed button's action.
// Owner: interactive TUI
#[test]
fn surface_form_is_edited_and_submitted_from_the_keyboard() {
    assert_pass("surface_form");
}

// Covers: Esc on a surface during a turn returns the keyboard to the
// composer instead of aborting the turn, typing then goes to the composer,
// and Alt+U returns to the surface. Under NO_COLOR the button the keyboard
// is on still shows.
// Owner: interactive TUI
#[test]
fn surface_escape_returns_the_keyboard_to_the_composer() {
    assert_pass("surface_escape");
}

// Covers: Enter is ignored once its control went away, until another key. Esc
// that aborts the turn is one, so the next Enter must send the draft.
// Owner: interactive TUI
#[test]
fn enter_sends_the_draft_after_a_control_went_away_and_an_abort() {
    assert_pass("surface_abort");
}

// Covers: a surface whose call returned leaves the keyboard alone, stays
// operable in the transcript, and its action wakes the idle session.
// Owner: interactive TUI
#[test]
fn surface_action_after_its_call_returned_reaches_the_model() {
    assert_pass("surface_idle_action");
}

// Covers: in minimal mode, a surface whose top is already in native
// scrollback shows in full while the keyboard is on it.
// Owner: interactive TUI minimal mode
#[test]
fn minimal_surface_shows_in_full_while_operated() {
    assert_pass("surface_idle_action_minimal");
}

// Covers: a reset replay must rebuild each surface once, without taking
// the keyboard, and the rebuilt surface must still send actions.
// Owner: interactive TUI as a daemon client
#[test]
fn surface_survives_a_reset_replay() {
    assert_pass("surface_reset");
}

// Covers: zen mode hides tool cards, and must not hide the surface a call
// waits on or the surface a returned call left.
// Owner: interactive TUI transcript under zen display policy
#[test]
fn surface_stays_in_zen_mode() {
    assert_pass("surface_zen");
}

// Covers: when the agent removes one item of a board, the item the user
// opened must stay open and the keyboard on its button, or the next Enter
// answers something else. The result names what the update removed.
// Owner: interactive TUI
#[test]
fn surface_board_keeps_the_users_place_when_an_item_goes() {
    assert_pass("surface_board");
}

// Covers: Alt+U must reach a waiting part even when its parent is closed, and
// a waiting part must not cut off a later surface that waits for nothing.
// Owner: interactive TUI
#[test]
fn surface_reveals_the_next_waiting_part() {
    assert_pass("surface_next_waiting");
}

// Covers: what the user entered on a surface and has not sent is there again
// after another session, a daemon restart and a quit; a password never
// reaches the disk, and what was sent does not come back.
// Owner: interactive TUI as a daemon client
#[test]
fn surface_keeps_what_was_entered_and_not_sent() {
    assert_pass("surface_unsent");
}

// Covers: a choice the user sent must not change or be taken back while the
// turn that took it runs, or the board shows an answer the agent never got. A
// question left open can still be answered, and the sent one again once the
// turn ends.
// Owner: interactive TUI
#[test]
fn surface_choice_is_locked_from_send_until_the_turn_ends() {
    assert_pass("surface_sent_choice");
}

// Covers: typing on a long list's search hides other items, Esc brings them
// back without leaving, and a found item's button must answer for that item.
// Owner: interactive TUI (PTY)
#[test]
fn surface_search_finds_an_item_and_answers_it() {
    assert_pass("surface_search");
}

// Covers: a small terminal can review both ends of a long prompt before answering.
// Owner: interactive TUI
#[test]
fn questionnaire_prompt_scroll() {
    assert_pass("questionnaire_prompt_scroll");
}

// Covers: the questionnaire shows the agent's reason; hover lifts and drops
// a choice, a click selects it without submitting, and a double click
// confirms it like Enter.
// Owner: interactive TUI
#[test]
fn questionnaire_choice_hover_click_and_double_click_submit() {
    assert_pass("questionnaire_click");
}

// Covers: the message and top keys, and that the view holds while a reply
// grows.
// Owner: interactive UX (PTY).
#[test]
fn message_keys_go_from_message_to_message() {
    assert_pass("message_jumps");
}

// Covers: any card opens and copies from the keyboard, and no key pressed for
// one answers a question that opens meanwhile.
// Owner: interactive UX (PTY).
#[test]
fn cards_open_and_copy_from_the_keyboard() {
    assert_pass("select_cards");
}

// Covers: a subagent's question that opens between turns shows beside the
// cards.
// Owner: interactive UX (PTY).
#[test]
fn a_question_between_turns_shows_beside_the_cards() {
    assert_pass("idle_question_beside_cards");
}

// Covers: a question that opens over a draft leaves it, its cursor and undo,
// and the keyboard; Enter sends the message, not the form's default, and Tab
// goes to the form and back.
// Owner: interactive UX (PTY).
#[test]
fn a_request_leaves_the_draft_and_its_keys_alone() {
    assert_pass("request_keeps_draft");
}

// Covers: Esc steps out of a question with its answers kept, the transcript
// shows answers with their questions, and a dismissed form lets the turn go on.
// Owner: interactive UX (PTY).
#[test]
fn esc_leaves_a_question_open_with_its_answers() {
    assert_pass("question_esc_keeps_answers");
}

// Covers: a message that starts with a path or another word that is no
// command is sent as typed; a mistyped command is named and kept.
// Owner: interactive UX (PTY).
#[test]
fn a_message_starting_with_a_slash_word_is_sent_or_kept() {
    assert_pass("slash_word_message");
}

// Covers: a single click never resolves an approval; a double click allows it
// and the turn resumes.
// Owner: interactive TUI
#[test]
fn approval_double_click_allows_and_resumes_turn() {
    assert_pass("approval_click");
}

// Covers: a click focuses an inline choice option without resolving it, and a
// double click confirms it like Enter.
// Owner: interactive TUI
#[test]
fn inline_choice_click_focuses_and_double_click_confirms() {
    assert_pass("inline_choice_click");
}

// Covers: clicking and wheeling the `/` palette move its highlight, and a
// double click completes the row like Tab without running it.
// Owner: interactive TUI
#[test]
fn slash_palette_click_highlights_and_double_click_completes() {
    assert_pass("slash_palette_click");
}

// Covers: a double click on an `@` palette row inserts that path.
// Owner: interactive TUI
#[test]
fn file_palette_double_click_inserts_path() {
    assert_pass("file_palette_click");
}

// Covers: a click selects an inline picker row without submitting; a double click submits it.
// Owner: interactive TUI
#[test]
fn inline_picker_click_selects_and_double_click_submits() {
    assert_pass("inline_picker_click");
}

// Covers: a click selects an overlay picker row; a double click submits it.
// Owner: interactive TUI
#[test]
fn overlay_picker_double_click_submits() {
    assert_pass("overlay_picker_double_click");
}

// Covers: panel scrollbar hover and drag scroll the body, and drag-select copies panel text.
// Owner: interactive TUI
#[test]
fn panel_scrollbar_drag_and_selection_copy() {
    assert_pass("panel_pointer");
}

// Covers: the side chat prompt edits like the main composer (multi-line,
// word keys, pointer, recall, collapsed paste) and stays pinned below a
// scrolled transcript.
// Owner: interactive TUI
#[test]
fn side_chat_composer_matches_main_composer() {
    assert_pass("side_composer");
}

// Covers: drag-select copies side chat text, and the side chat scrollbar drags.
// Owner: interactive TUI
#[test]
fn side_chat_selection_copy_and_scrollbar_drag() {
    assert_pass("side_chat_pointer");
}

// Covers: provider and model hover and click as one target that opens the
// model picker; a reasoning click cycles the effort; a model without
// reasoning paints no reasoning target.
// Owner: interactive TUI
#[test]
fn statusline_model_and_reasoning_clicks() {
    assert_pass("statusline_model_click");
    assert_pass("statusline_no_reasoning_click");
}

// Covers: hovering a composer attachment offers removal, and clicking removes it.
// Owner: interactive TUI
#[test]
fn composer_attachment_click_removes_it() {
    assert_pass("attachment_click_remove");
}

// Covers: the drag highlight updates before release, and clicking into a
// recalled prompt keeps the stashed draft for Down. Owner: interactive TUI
#[test]
fn text_selection_highlight_follows_drag_before_release() {
    assert_pass("text_selection_drag");
}

// Covers: scrolling a resumed session reaches its first rows and the header,
// and find reaches the header and returns to the same rows.
// Owner: interactive TUI
#[test]
fn resume_scrollback() {
    assert_pass("resume_scrollback");
}

// Covers: find steps through matches, and Esc and Enter leave it as they say.
// Owner: interactive TUI
#[test]
fn transcript_search() {
    assert_pass("transcript_search");
}

// Covers: find reaches text that folded cards hide, also from a paste.
// Owner: interactive TUI
#[test]
fn transcript_search_folded() {
    assert_pass("transcript_search_folded");
}

// Covers: tool cards show stderr, plain text and true search counts.
// Owner: interactive TUI
#[test]
fn tool_card_output() {
    assert_pass("tool_card_output");
}

// Covers: hovering a collapsed tool card lifts its text and reverts on exit,
// and click-to-expand still works through the shared hit-test path.
// Owner: interactive TUI
#[test]
fn tool_card_hover_lifts_text_and_expands_on_click() {
    assert_pass("tool_card_hover");
}

#[test]
fn screen_text_selection_copies_composer_text() {
    assert_pass("screen_text_selection");
}

// Covers: dismissing a subagent's questionnaire while its parent's turn runs
// dismisses only the questionnaire.
// Owner: interactive delegated-questionnaire routing (PTY)
#[test]
fn background_agent_questionnaire_cancel_leaves_the_parent_turn_running() {
    assert_pass("cancel_background_agent_questionnaire");
}

#[test]
fn background_agent_questionnaire_is_answered_in_parent_tui() {
    assert_pass("background_agent_questionnaire");
}

// Covers: a subagent that asks after its parent's turn ended still reaches
// the person, and its answer the subagent, with no parent turn in between.
// Owner: interactive delegated-questionnaire routing (PTY)
#[test]
fn late_background_agent_questionnaire_is_answered_while_idle() {
    assert_pass("late_background_agent_questionnaire");
}

// Covers: completed reasoning can be revealed and hidden retroactively, in zen
// mode too. Owner: interactive TUI
#[test]
fn reasoning_output_toggles_retroactively() {
    assert_pass("reasoning_output_retroactive");
}

// Covers: workflow tools run without a second form and keep live progress.
// Owner: interactive TUI
// Requires the verified-handle workflow command adapter; other platforms fail closed.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn workflow_tools_run_in_the_background() {
    assert_pass("workflow_background");
}

// Covers: questionnaire timeouts submit fallback answers with distinct
// provenance, and any interaction pauses the fallback. Owner: interactive TUI
#[test]
fn questionnaire_timeout_falls_back_unless_interrupted() {
    for scenario in ["questionnaire_timeout", "questionnaire_timeout_pause"] {
        assert_pass(scenario);
    }
}

// Covers: a long supervised process approval can be inspected, left open
// with Esc, and then cancelled with its turn.
// Owner: interactive approval UX
#[test]
fn supervised_approval_can_be_inspected_and_cancelled() {
    assert_pass("supervised_approval");
}

// Covers: codemode cards show script generation past the collapsed budget and
// keep streaming after the argument buffer passes 4096 bytes.
// Owner: interactive TUI
#[test]
fn codemode_cards_stream_script_generation() {
    for scenario in ["codemode_card", "codemode_large_script_stream"] {
        assert_pass(scenario);
    }
}

// Covers: steering queued during a tool can be inspected and retracted.
// Owner: interactive turn orchestration (PTY)
#[test]
fn steering_can_be_retracted_during_a_tool() {
    assert_pass("retract_steering_during_tool");
}

// Covers: a draft's opt-in resets on /new and blocks the first prompt
// instead of falling back when the daemon cannot honor it.
// Owner: interactive TUI as a daemon client
#[test]
fn persistent_reasoning() {
    assert_pass("persistent_reasoning");
}

// Covers: /fast suggestions follow model switches, and fast mode turned off
// on a model that has none stays off once the session returns to a model
// that has it. Owner: interactive TUI
#[test]
fn fast_command_suggestions_follow_model_switches() {
    for scenario in [
        "fast_command_discovery",
        "daemon_fast_off_without_fast_mode",
    ] {
        assert_pass(scenario);
    }
}

// Covers: the status line's pull request comes from the daemon, through
// `[forges]`: ready, conflicting, merged, in a new session, and linked.
// Owner: interactive TUI (PTY).
#[test]
fn pull_request_status() {
    assert_pass("pull_request_status");
}

// Covers: a ready pull request is green after launch in a terminal that never
// reports its focus, before any key.
// Owner: interactive TUI (PTY).
#[test]
fn pull_request_at_launch() {
    assert_pass("pull_request_at_launch");
}

// Covers: `/pr` merges only what it showed, once, after a pause; keeps and
// sends a comment; links and unlinks.
// Owner: interactive TUI (PTY).
#[test]
fn pull_request_view() {
    assert_pass("pull_request_view");
}

// Covers: `/pr` lists the pull requests of the sessions a session started,
// and unlinks one from the session its question names.
// Owner: interactive TUI (PTY).
#[test]
fn pull_request_list() {
    assert_pass("pull_request_list");
}

// Covers: `/pr` shows and merges the pull requests of the repositories a
// folder holds, with nothing linked.
// Owner: interactive TUI (PTY).
#[test]
fn pull_request_folder() {
    assert_pass("pull_request_folder");
}

// Covers: `/pr` opens on a list for a session alone whose folder's
// repositories have many pull requests. Owner: interactive TUI (PTY).
#[test]
fn pull_request_folder_list() {
    assert_pass("pull_request_folder_list");
}

// Covers: Tab completes one nested path component at a time in the inline
// shell composer. Owner: interactive TUI
#[test]
fn inline_shell_tab_completes_nested_paths() {
    assert_pass("shell_tab_completion");
}

// Covers: the sessions tool's search and read cards collapse and expand over
// real session evidence. Owner: interactive TUI
#[test]
fn sessions_tool_cards_show_real_evidence() {
    assert_pass("sessions_tool_cards");
}

// Covers: session-control calls draw cards that name the session and what
// happened, live and on replay. Owner: interactive TUI
#[test]
fn sessions_control_cards_name_the_session() {
    assert_pass("sessions_control_cards");
}

// Covers: a mid-turn change reaches an open follower and its next worker
// after removing a local override. Owner: interactive TUI as a daemon client.
#[test]
fn child_sessions_follow_live() {
    assert_pass("child_sessions_follow_live");
}

// Covers: reasoning levels survive compatible pinned-model cycles and normalize
// for incompatible ones, idle or queued during a turn. Owner: interactive TUI
#[test]
fn pinned_model_cycles_normalize_reasoning() {
    for scenario in ["cycle_reasoning_idle", "cycle_reasoning_queued"] {
        assert_pass(scenario);
    }
}

// Covers: dual-grant OAuth offers browser or device-code even with a browser.
// Owner: interactive login UX
#[test]
fn oauth_login_offers_a_flow_choice() {
    assert_pass("login_oauth_flow_choice");
}

// Covers: quiet subagent notices queue and coalesce, and a notice at the
// completion checkpoint does not buy another provider request.
// Owner: interactive turn orchestration (PTY)
#[test]
fn quiet_subagent_notices_coalesce_without_extra_requests() {
    for scenario in ["quiet_subagent_notices", "quiet_subagent_running_notices"] {
        assert_pass(scenario);
    }
}

// Covers: boundary notices keep a streaming message intact, and a pending
// background failure is folded in before the parent turn completes.
// Owner: interactive turn orchestration (PTY)
#[test]
fn boundary_notices_arrive_without_breaking_the_turn() {
    for scenario in ["streaming_boundary_notice", "boundary_notifications"] {
        assert_pass(scenario);
    }
}

// Covers: pending input stays below the activity rail while a process is live.
// Owner: interactive TUI
#[test]
fn pending_input_stays_below_the_activity_rail() {
    assert_pass("pending_input_below_activity");
}

// Covers: with `behavior.keep_cache_warm` off, `process start` offers no
// `keep_warm`.
// Owner: interactive UX (PTY)
#[test]
fn keep_warm_is_not_offered_when_the_setting_is_off() {
    assert_pass("keep_warm_off");
}

// Covers: the daemon pings an idle session's prompt cache as its schedule
// comes due, a ping that read the cache earns another, one that missed stops
// the warming with a notice, the status line counts the pings only while it
// warms, and `/info` totals the spend.
// Owner: interactive UX (PTY)
#[test]
fn keep_warm_pings_the_prompt_cache_while_a_process_holds_it() {
    assert_pass("keep_warm_pings");
}

// Covers: the status line drops the cache-warming counter when the daemon
// that warmed restarts or stops, which nothing reports to the TUI.
// Owner: interactive TUI as a daemon client
#[cfg(unix)]
#[test]
fn keep_warm_counter_goes_with_the_daemon_that_warmed() {
    assert_pass("keep_warm_daemon_gone");
}

// Covers: Esc cancels an inline shell, idle or during a model turn, which goes
// on, and `!!` and `!` commands run to their end during one.
// Owner: interactive UX (PTY)
#[test]
fn inline_shells_run_and_cancel_during_a_turn() {
    assert_pass("inline_shell_during_turn");
}

// Covers: resuming a saved session follows it in the daemon and shows its
// prompt, tool card, and answer.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_resume_shows_the_saved_conversation() {
    assert_pass("daemon_resume");
}

// Covers: `/resume` lists this folder's sessions, by their Markdown prompts as
// plain text, and deletes one once confirmed; `/sessions` lists every
// folder's.
// Owner: interactive TUI
#[test]
fn session_commands_list_one_folder_or_all() {
    assert_pass("session_commands");
}

// Covers: a pre-1.11 session file is refused naming rho 2.x when resumed, and
// leaves the list of sessions working.
// Owner: session persistence, through the TUI
#[test]
fn pre_tree_session_is_refused_naming_the_release_that_opens_it() {
    assert_pass("pre_tree_session");
}

// Covers: quit during a daemon turn leaves it running and prints a usable
// resume hint for a new saved session, but not an untouched session.
// Owner: interactive daemon session lifecycle
#[test]
fn daemon_detach_preserves_the_turn_and_resume_hint() {
    assert_pass("daemon_detach");
}

// Covers: the daemon-hosted TUI reconnects across a daemon restarting in
// place, keeps its conversation without an error, and its next prompt runs
// in the restarted daemon (#1713).
// Owner: interactive daemon session lifecycle
#[test]
fn daemon_restart_keeps_the_tui_following_its_session() {
    assert_pass("daemon_restart");
}

// Covers: after `rho daemon stop` the TUI leaves the daemon stopped, follows
// its session again once one runs, and its next message starts one (#2718).
// Owner: interactive daemon session lifecycle
#[test]
fn daemon_stop_lets_the_tui_go_on_with_its_session() {
    assert_pass("daemon_stop");
}

// Covers: a steer another session sends shows as a one-line card naming
// its sender, expandable, live and on replay, and rho's restart turn as the
// notice live clients see, also when the session is resumed.
// Owner: interactive TUI as a daemon client (message origins)
#[test]
fn message_origins_show_who_wrote_a_message() {
    assert_pass("message_origins");
}

// Covers: a TUI whose daemon is another build of its protocol version says
// so at launch, with what `rho daemon restart` would interrupt (#1776).
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_build_skew_shows_at_launch() {
    assert_pass("daemon_build_skew");
}

// Covers: Ctrl+T lists every session beside a turn, answers another
// project's ask only once Tab was pressed, and opens that session.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_answers_and_opens_another_project() {
    assert_pass("daemon_sessions_list");
}

// Covers: the sessions list starts, stops, renames, messages, opens and
// deletes a session.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_acts_on_a_session() {
    assert_pass("daemon_sessions_list_actions");
}

// Covers: the list opens no saved session in a TUI under `--no-save`.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_opens_nothing_under_no_save() {
    assert_pass("daemon_sessions_list_no_save");
}

// Covers: the list starts a session in its own git worktree, and finds it by
// the worktree's branch (#1673).
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_starts_a_session_in_a_worktree() {
    assert_pass("daemon_sessions_list_worktree");
}

// Covers: the list unfolds the subagent a session started, and Enter on it
// opens its run read-only.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_opens_a_subagents_run() {
    assert_pass("daemon_sessions_list_child");
}

// Covers: the list says a session failed and why, and keeps what was typed for
// a start the daemon refused (#2710).
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_shows_failures_and_keeps_a_refused_start() {
    assert_pass("daemon_sessions_list_failures");
}

// Covers: the list says that the daemon stopped, and lists sessions again once
// one runs (#2710).
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_sessions_list_says_when_the_daemon_stopped() {
    assert_pass("daemon_sessions_list_stopped");
}

// Covers: a prompt sent while a restarted daemon connects the session's MCP
// servers again is held, as at startup, and runs once they have.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_restart_holds_a_prompt_while_mcp_connects_again() {
    assert_pass("daemon_restart_mcp");
}

// Covers: a prompt sent from the TUI runs in the daemon: its user row shows
// once, its tool card and reply stream in, and the composer is idle once the
// session rests.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_prompt_streams_the_turn_and_returns_to_idle() {
    assert_pass("daemon_prompt");
}

// Covers: Esc cancels the daemon's running turn, the transcript says the
// model was interrupted, and the next prompt runs.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_cancel_interrupts_the_turn_and_returns_to_idle() {
    assert_pass("daemon_cancel");
}

// Covers: the statusline's cost follows a response while the daemon streams
// it, and the finished turn counts it once.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_stream_cost_follows_the_response() {
    assert_pass("daemon_stream_cost");
}

// Covers: a rate-limited provider request shows the retry's status while
// the retried request runs, then its reply.
// Owner: interactive TUI
#[test]
fn provider_retry_shows_its_status_then_the_reply() {
    assert_pass("provider_retry");
}

// Covers: a long wait to retry a provider that broke off mid-reply shows
// at once, and Esc ends it.
// Owner: interactive TUI
#[test]
fn provider_outage_shows_the_wait_and_cancels() {
    assert_pass("provider_outage");
}

// Covers: a reply that was cut off, refused, failed or stopped says so, and
// a stopped one still does once its session opens again.
// Owner: interactive TUI
#[test]
fn a_turn_says_how_it_ended() {
    assert_pass("turn_ends");
}

// Covers: the provider's own web search shows as a finished card with its
// query.
// Owner: interactive TUI
#[test]
fn web_search_activity_shows_a_finished_card() {
    assert_pass("web_search_activity");
}

// Covers: a turn the provider failed with a diagnostic shows the
// diagnostic.
// Owner: interactive TUI
#[test]
fn provider_diagnostic_shows_on_a_failed_turn() {
    assert_pass("provider_diagnostic");
}

// Covers: `/agents create` loads the creator skill, and an agent without the
// creator's tools is told which it lacks; the daemon runs the creator.
// Owner: interactive TUI agent creator
#[test]
fn agent_creator_starts_or_names_missing_tools() {
    for scenario in ["create_agent_command", "create_agent_missing_tools"] {
        assert_pass(scenario);
    }
}

// Covers: the model picker opens and dismisses, the pin cycle moves through
// pinned models, and `/model` toggles its pinned and all views.
// Owner: interactive TUI model picker
#[test]
fn model_picker_opens_and_cycles_pinned_models() {
    for scenario in ["open_model_picker", "cycle_and_pinned_model_picker"] {
        assert_pass(scenario);
    }
}

// Covers: in supervised mode, a daemon turn's write opens the TUI's approval
// prompt, Allow once answers the daemon, and the turn completes with the
// write done.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_approval_allows_the_turns_write() {
    assert_pass("daemon_approval");
}

// Covers: Enter on the approval prompt's default denies the daemon turn's
// write, and the turn completes with it refused.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_approval_denies_the_turns_write() {
    assert_pass("daemon_approval_deny");
}

// Covers: daemon permission changes affect tools and mid-turn configure does
// not block cancellation. Owner: interactive TUI daemon settings.
#[test]
fn daemon_permission_changes_do_not_block_the_turn() {
    assert_pass("daemon_permission_mode");
}

// Covers: `/config` saves through the daemon: a client setting takes effect
// live, vim mode turns on and back off from the default row, an agent setting
// shows its saved value once confirmed and a refused one says why, and
// lowering the prompt history limit asks first.
// Owner: interactive TUI settings screen as a daemon client.
#[test]
fn daemon_config_changes_settings_through_the_daemon() {
    assert_pass("daemon_config");
}

// Covers: a refused setting says why on the open page and never reads as
// saved, `/config` search finds what it names, the status line follows a new
// default model before the first prompt, and `/theme` saves its choice and
// marks a broken theme file.
// Owner: interactive TUI settings screen.
#[test]
fn config_says_what_happened() {
    assert_pass("config_feedback");
}

// Covers: `/advisor on` without a model asks for one, Space filters its page,
// the session's next turn takes the advisor, and `/advisor off` turns it off.
// Owner: interactive TUI `/advisor` as a daemon client.
#[test]
fn daemon_advisor_reaches_the_next_turn() {
    assert_pass("daemon_advisor");
}

// Covers: hidden header hints come back live from the daemon `/config`.
// Owner: interactive TUI header as a daemon client.
#[test]
fn header_hints_toggle_live() {
    assert_pass("header_hints_toggle");
}

// Covers: `/remember`, `/title`, and `!` output land in the daemon's
// session: a TUI reopening it replays the added rows.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_session_takes_context_added_without_a_turn() {
    assert_pass("daemon_session_context");
}

// Covers: `/add-dir` widens the daemon's session, which a reopening TUI
// still lists, and `/context` and `/hooks` show the daemon's reports; `/hooks`
// never calls a hooks file it could not read not found.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_session_adds_a_directory_and_reports_on_itself() {
    assert_pass("daemon_session_reports");
}

// Covers: `/login` has the daemon check and save an API key, and `/logout`
// has it delete the credential.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_saves_and_deletes_a_key_for_the_tui() {
    assert_pass("daemon_login");
}

// Covers: a server that needs an OAuth sign-in waits for `/mcp login`,
// which signs it in through the daemon, and the session then starts it.
// Owner: interactive TUI as a daemon client.
#[test]
fn mcp_login_signs_a_server_in_through_the_daemon() {
    assert_pass("daemon_mcp_login");
}

// Covers: the workflow hub starts its run in the daemon, where it keeps
// going after the TUI quits and shows on the rail of the next one, and
// `/codemode` saves the mode through the daemon.
// Owner: interactive TUI as a daemon client (#1667)
// Requires the verified-handle workflow command adapter; other platforms fail closed.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn daemon_runs_the_workflow_the_hub_starts() {
    assert_pass("daemon_workflow");
}

// Covers: a workflow the hub starts during MCP connect is held, Esc cancels
// it, and one still held starts once the servers connected.
// Owner: interactive TUI as a daemon client
// Requires the verified-handle workflow command adapter; other platforms fail closed.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn daemon_holds_a_hub_workflow_start_during_mcp_connect() {
    assert_pass("daemon_workflow_hold");
}

// Covers: a finished workflow row stays on the rail while a busy turn holds
// back its result, and leaves with the result.
// Owner: interactive workflow rail
// Requires the verified-handle workflow command adapter; other platforms fail closed.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn workflow_row_waits_for_its_result() {
    assert_pass("workflow_result_rail");
}

// Covers: a daemon session's turn is checkpointed, and `/rewind` has the
// daemon put its file and the conversation back.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_rewinds_a_turns_file_and_conversation() {
    assert_pass("daemon_rewind");
}

// Covers: `/tree` in a daemon session restores an earlier turn, the daemon
// continues from it, and a reopened session shows that branch.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_restores_an_earlier_turn_from_the_tree() {
    assert_pass("daemon_tree");
}

// Covers: `/new`, `/resume`, and the `--resume` list switch the daemon
// session the TUI follows; a launch flag's setting carries into `/new`.
// Owner: interactive TUI as a daemon client (#1667)
#[test]
fn daemon_tui_switches_the_session_it_follows() {
    assert_pass("daemon_switch");
}

// Covers: messages queued during a turn are listed in every terminal, held on
// Stop, and run in order once the first is taken back and sent.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_tui_lists_queued_messages_and_takes_the_first_back() {
    assert_pass("daemon_queue");
}

// Covers: Stop puts the first queued message in the message box of the one
// terminal that stopped the turn, and a daemon or a TUI killed on the way
// neither loses it nor runs it twice.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_tui_takes_the_first_queued_message_back_on_stop() {
    assert_pass("daemon_queue_stop");
}

// Covers: a session is left while its turn runs; its queued messages run, and
// its unsent text comes back on return, after a kill and after a quit.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_tui_leaves_a_running_session_and_keeps_unsent_text() {
    assert_pass("daemon_leave");
}

// Covers: the TUI opens its daemon session with the first prompt, so an
// unprompted launch or `/new` leaves no job, and settings chosen before
// that prompt are the ones the session runs on.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_tui_opens_its_session_with_the_first_prompt() {
    assert_pass("daemon_lazy_session");
}

// Covers: `/new` opens its session on config.toml as it is then, under the
// launch's flags and the picks config.toml left alone, and a config.toml
// that no longer loads fails that session's first prompt with the daemon's
// error.
// Owner: interactive TUI as a daemon client
#[test]
fn daemon_tui_new_session_reads_the_current_config() {
    assert_pass("daemon_new_session_config");
}

// Covers: MCP inventory belongs to the daemon session even when the new client's
// config differs, and remains inspectable behind a queued mid-turn configure.
// Owner: interactive TUI as a daemon client.
#[test]
fn daemon_mcp_inventory_uses_the_session_without_waiting_for_the_turn() {
    assert_pass("daemon_mcp_inventory");
}

// Covers: a configured MCP server's command runs once, in the daemon, and the
// TUI starts no second copy of it.
// Owner: interactive TUI as a daemon client.
#[test]
fn daemon_mcp_servers_start_only_in_the_daemon() {
    assert_pass("daemon_mcp_owner");
}

// Covers: the suggested next message shows in the empty message box, Tab
// types it, and only Enter after that sends it.
// Owner: interactive TUI (PTY).
#[test]
fn suggested_next_message() {
    assert_pass("suggested_next_message");
}
