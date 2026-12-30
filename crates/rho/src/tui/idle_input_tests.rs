use ratatui::text::Line;

use super::super::{
    activity::ActivityStatus, app_state::SessionUiPhase, command_palette::slash_command_args,
    commands, paste_burst, tests::test_app, ActivityPhase, ChatMedia, ChatTextDocument, TurnPrompt,
};
use super::HeldTurn;

fn attached_document() -> ChatMedia {
    ChatMedia::TextDocument(ChatTextDocument {
        name: "queued.txt".into(),
        mime: "text/plain".into(),
        body: "private attachment".into(),
        truncated: false,
        warnings: Vec::new(),
    })
}

// Covers: a command that sends no prompt must not leave attachments in composer state.
// Owner: slash-command submission ownership
#[test]
fn command_submission_takes_queued_media() {
    let command = "/help";
    let mut app = test_app();
    app.input_ui
        .push_ready_attachment(attached_document(), None);
    app.input_ui.set_text(command.to_owned());
    let invocation = commands::parse_command(command).unwrap().unwrap();

    let submission = app.take_command_submission(
        invocation,
        TurnPrompt::standard(command.to_owned(), command.to_owned()),
    );

    assert_eq!(submission.media_len(), 1);
    assert!(app.input_ui.attachments().is_empty());
    assert!(app.input_ui.text().is_empty());
}

fn held_turn(display: &str) -> HeldTurn {
    HeldTurn {
        turn: TurnPrompt::standard(display.to_owned(), display.to_owned()),
        media: Vec::new(),
        paste_segments: Vec::new(),
        origin: super::HeldOrigin::Composer,
    }
}

// Covers: esc must hand held turns back to the composer, newest first, and
// must not overwrite text typed since the hold.
// Owner: idle input key handling
#[test]
fn esc_takes_back_held_turns_newest_first() {
    let mut app = test_app();
    app.held_turns.push_back(held_turn("first"));
    app.held_turns.push_back(held_turn("second"));

    app.take_back_held_turn();
    assert_eq!(app.input_ui.text(), "second");
    assert_eq!(app.held_turns.len(), 1);

    // The composer now holds the recovered prompt, so a second esc must leave
    // it alone rather than replace it with the older hold.
    app.take_back_held_turn();
    assert_eq!(app.input_ui.text(), "second");
    assert_eq!(app.held_turns.len(), 1);
}

// Covers: esc must cancel a workflow launch the hub is holding even while
// the composer holds a draft, which it leaves alone, since the launch has
// no text to hand back; an older composer hold then stays held.
// Owner: idle input key handling
#[test]
fn esc_cancels_a_held_hub_launch_over_a_draft() {
    let mut app = test_app();
    app.held_turns.push_back(held_turn("typed"));
    app.held_turns.push_back(HeldTurn {
        origin: super::HeldOrigin::WorkflowHub,
        ..held_turn("/workflow:build")
    });
    app.input_ui.set_text("draft".to_owned());

    app.take_back_held_turn();
    app.take_back_held_turn();

    let held: Vec<_> = app
        .held_turns
        .iter()
        .map(|held| held.turn.display.as_str())
        .collect();
    assert_eq!((app.input_ui.text(), held), ("draft", vec!["typed"]));
}

fn line_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

// Covers: an MCP hold is idle UI with LoadingToolSources activity, not a pending-input item.
// Owner: idle input hold/release
#[test]
fn mcp_hold_uses_connecting_activity_without_joining_pending_input() {
    let mut app = test_app();
    app.hold_turn(
        TurnPrompt::standard("hold-me".into(), "hold-me".into()),
        Vec::new(),
        Vec::new(),
    );

    assert_eq!(app.turn.session_ui(), SessionUiPhase::Idle);
    assert_eq!(
        app.activity_status(),
        Some(ActivityStatus::Parent {
            phase: ActivityPhase::LoadingToolSources,
            retry: None,
            calls: Default::default(),
            background: crate::tui::activity::BackgroundCounts::default(),
        })
    );
    let lines = app.pending_input_lines(80);
    assert_eq!(lines.len(), 1);
    assert!(line_text(&lines[0]).contains("HOLD"));
    assert!(line_text(&lines[0]).contains("hold-me"));
    assert!(!line_text(&lines[0]).contains("pending input"));

    app.take_back_held_turn();
    assert_eq!(app.input_ui.text(), "hold-me");
    assert!(app.held_turns.is_empty());
    assert_eq!(app.activity_status(), None);
}

fn collapsible_paste() -> String {
    (1..=paste_burst::PASTE_COLLAPSE_MIN_LINES)
        .map(|i| format!("line{i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

// Covers: pasted /create-agent text must feed the model from expanded input,
// not the collapsed composer display.
// Owner: slash-command submission ownership
#[test]
fn pasted_create_agent_request_uses_expanded_model_input() {
    let mut app = test_app();
    let pasted = collapsible_paste();
    app.insert_input_text("/create-agent ");
    app.insert_pasted_input_text(&pasted);
    let expanded = app.expanded_input().trim().to_string();
    let display = app.input_ui.text().trim().to_string();
    let invocation = app.parse_input_command().unwrap().unwrap();
    let submission = app.take_command_submission(
        invocation,
        TurnPrompt::standard(expanded.clone(), display.clone()),
    );

    assert_eq!(slash_command_args(submission.model()).trim(), pasted);
    assert_eq!(submission.display(), display);
    assert_ne!(slash_command_args(submission.display()).trim(), pasted);
}

// Covers: `/agents create` execute path must drop the sub-action token from
// expanded model input, including a pasted request body.
// Owner: slash-command submission ownership
#[test]
fn pasted_agents_create_request_strips_create_token() {
    let mut app = test_app();
    let pasted = collapsible_paste();
    app.insert_input_text("/agents create ");
    app.insert_pasted_input_text(&pasted);
    let expanded = app.expanded_input().trim().to_string();
    let invocation = app.parse_input_command().unwrap().unwrap();
    assert_eq!(
        rho_sessions::commands::create_agent_request(
            &invocation.name,
            slash_command_args(&expanded)
        ),
        pasted
    );
}

// Covers: Esc must restore TurnPrompt::command display, not the expanded
// model prompt held for MCP connect.
// Owner: idle input hold/release
#[test]
fn esc_restores_held_command_display_exactly() {
    let mut app = test_app();
    let display = "/create-agent a read-only reviewer";
    let model = format!(
        "Create a new Rho agent through the guided workflow. User request: {}",
        "a read-only reviewer"
    );
    app.hold_turn(
        TurnPrompt::command(model, display.to_owned()),
        Vec::new(),
        Vec::new(),
    );

    app.take_back_held_turn();
    assert_eq!(app.input_ui.text(), display);
    assert!(app.held_turns.is_empty());
}

// Covers: reset without a capability event must not send held prompts as
// ordinary turns. Matrix cannot open a live, opted-in Responses session.
// Owner: TUI's local prompt queue, before it reaches the daemon.
#[test]
fn persistent_reasoning_reset_returns_held_input() {
    for reset in [None, Some(false)] {
        let mut app = test_app();
        app.show_persistent_reasoning(Some(true));
        app.held_turns.push_back(held_turn("held prompt"));
        app.input_ui.set_text("unsent draft".to_owned());

        app.clear_daemon_transcript();
        app.show_persistent_reasoning(Some(true));
        assert_eq!(app.held_turns.len(), 1);
        app.clear_daemon_transcript();
        app.show_persistent_reasoning(reset);

        pretty_assertions::assert_eq!(
            (
                app.held_turns.len(),
                app.input_ui.text(),
                app.command_context()
                    .is_discoverable(commands::CommandId::Persistent),
            ),
            (0, "held prompt\n\nunsent draft", reset.is_some()),
        );
    }
}
