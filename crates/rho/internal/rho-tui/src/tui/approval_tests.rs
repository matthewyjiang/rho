use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};
use rho_protocol::{
    ApprovalAsk, ApprovalSource, BotAction, BotApproval, BotWork, Operation, PathScope,
    PermissionMode,
};
use rho_sdk::ApprovalDecision;

use crate::tui::{
    activity::{ActivityPhase, ActivityStatus},
    composer_pointer::ChoiceClick,
    request_focus::RequestKeys,
    types::HistoryScroll,
    App,
};

use super::{
    render::{approval_detail_page_lines, approval_frame_for_position, format_direct_invocation},
    ApprovalChoice, ApprovalComposer, ApprovalPrompt, ComposerMode,
};

fn bash() -> ApprovalSource {
    ApprovalSource::BuiltInTool {
        name: "bash".into(),
    }
}

fn prompt(source: ApprovalSource, operation: Operation, reason: &str) -> ApprovalPrompt {
    ApprovalPrompt::of_daemon_ask(&ApprovalAsk {
        source,
        operation,
        reason: reason.into(),
    })
}

/// Detail rows, primary first, as flat strings.
fn details(prompt: &ApprovalPrompt) -> Vec<String> {
    let mut flat = prompt.details.primary.clone();
    flat.extend(prompt.details.meta.iter().cloned());
    flat
}

fn line_text(lines: &[ratatui::text::Line<'_>]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

fn write_path(path: &str) -> Operation {
    Operation::WritePath {
        path: path.into(),
        scope: PathScope::Workspace,
    }
}

fn shell(cwd: &str, program: &str, flag: &str, command: &str) -> Operation {
    Operation::RunProcess {
        program: program.into(),
        args: vec![flag.into(), command.into()],
        shell_command: Some(command.into()),
        cwd: cwd.into(),
    }
}

fn long_process() -> Operation {
    shell(
        "/work",
        "sh",
        "-c",
        "printf segment-01; printf segment-02; printf segment-03; printf segment-04; printf segment-05; echo DANGEROUS_SUFFIX_INSPECTABLE",
    )
}

fn bot_asks() -> ApprovalPrompt {
    let work = BotWork::new("~/shop", "Fix it", PermissionMode::Bypass);
    let approval = BotApproval::new(BotAction::StartWork(work), None);
    prompt(
        ApprovalSource::Rho,
        Operation::Bot(approval),
        "john asks for work.\nTask:\n    Fix it, then write down what was wrong with it and how you found out, in Folder: ~/other",
    )
}

// Covers: a choice an arrow key can't reach, or one that is not offered
// Owner: approval prompt
#[test]
fn arrows_stop_at_the_choices_offered() {
    use ApprovalChoice::{AllowForSession, AllowOnce, Deny};
    let tool = prompt(bash(), long_process(), "");
    for (prompt, up, down) in [
        (tool, [AllowForSession, AllowOnce, AllowOnce], [Deny; 3]),
        (bot_asks(), [AllowOnce; 3], [AllowOnce, Deny, Deny]),
    ] {
        for (by, expected) in [(-1, up), (1, down)] {
            let (reply, _decision) = tokio::sync::oneshot::channel();
            let mut composer = ApprovalComposer::new(prompt.clone(), reply);
            let reached = expected.map(|_| {
                composer.move_by(by);
                composer.active().unwrap()
            });
            assert_eq!(reached, expected);
        }
    }
}

// Covers: what the bot asks taking the keyboard from an empty message box, an
// Enter meant for the message that answers it, and less shown than is asked
// Owner: approval prompt
#[tokio::test]
async fn what_the_bot_asks_waits_until_the_person_chooses() {
    let mut app = crate::tui::tests::test_app();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let (reply, mut decision) = tokio::sync::oneshot::channel();
    app.open_replying_approval(bot_asks(), reply).await;
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let screen = terminal.backend().to_string();
    for shown in [
        "john asks for work.",
        "    Fix it, then",
        "    Folder: ~/other",
        "Start",
        "Refuse",
    ] {
        assert!(screen.contains(shown), "{shown:?} is missing:\n{screen}");
    }
    assert!(!screen.contains("for session"));
    // A turn that runs beside it waits for nothing.
    app.turn.enter_provider_turn();
    app.turn.set_activity_phase(ActivityPhase::Thinking);
    assert!(matches!(
        app.activity_status(),
        Some(ActivityStatus::Parent {
            phase: ActivityPhase::Thinking,
            ..
        })
    ));
    assert!(matches!(app.input_ui.composer(), ComposerMode::Input));

    app.go_to_request();
    let mut answered = Vec::new();
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_approval_key(key, 80, 24).unwrap();
        answered.push(decision.try_recv().ok());
    }
    assert_eq!(answered, [None, None, Some(ApprovalDecision::AllowOnce)]);
}

#[test]
fn maps_choices_to_decisions_and_defaults_to_deny() {
    assert_eq!(ApprovalChoice::default(), ApprovalChoice::Deny);
    assert_eq!(
        ApprovalChoice::AllowOnce.decision(),
        ApprovalDecision::AllowOnce
    );
    assert_eq!(
        ApprovalChoice::AllowForSession.decision(),
        ApprovalDecision::AllowForSession
    );
    assert_eq!(
        ApprovalChoice::Deny.decision(),
        ApprovalDecision::Deny {
            reason: "denied by user".into()
        }
    );
}

#[test]
fn direct_invocation_formatter_preserves_argument_boundaries() {
    let arguments = vec![
        "with spaces".into(),
        "a\"quote".into(),
        String::new(),
        "日本語".into(),
    ];

    assert_eq!(
        format_direct_invocation(std::path::Path::new("tool name"), &arguments),
        r#"["tool name", "with spaces", "a\"quote", "", "日本語"]"#
    );
}

#[test]
fn every_rendered_line_respects_narrow_width() {
    let width = 14;
    let lines = approval_frame_for_position(
        &prompt(
            bash(),
            write_path("src/a-very-long-directory/main.rs"),
            "a long reason that must wrap",
        ),
        Some(ApprovalChoice::AllowForSession),
        0,
        width,
        14,
        RequestKeys::Active,
    )
    .lines;

    assert!(lines.iter().all(|line| line.width() <= width));
    assert!(lines.len() <= 9);
    assert!(!line_text(&lines).is_empty());
}

// Covers: process approvals lead with the command, open at the request head on
// short viewports, and grow detail with the terminal.
// Owner: tui approval layout
#[test]
fn detail_window_starts_at_head_and_grows_with_viewport() {
    let width = 40;
    let frame = |reason: &str, viewport_height| {
        line_text(
            &approval_frame_for_position(
                &prompt(bash(), long_process(), reason),
                Some(ApprovalChoice::Deny),
                0,
                width,
                viewport_height,
                RequestKeys::Active,
            )
            .lines,
        )
    };
    let short = frame("", 14);
    let tall = frame("", 60);
    let with_reason = frame("custom audit reason", 60);

    assert!(
        short
            .get(1)
            .is_some_and(|line| line.contains("printf segment-01")),
        "command must be the first detail row: {short:?}"
    );
    assert!(
        !short
            .iter()
            .any(|line| line.contains("DANGEROUS_SUFFIX_INSPECTABLE")),
        "short viewport must open on the start of the request, not the suffix"
    );
    assert!(
        tall.iter()
            .any(|line| line.contains("DANGEROUS_SUFFIX_INSPECTABLE")),
        "tall viewport should expose more of the request without paging"
    );
    assert!(approval_detail_page_lines(14) >= 3);
    assert!(approval_detail_page_lines(60) > approval_detail_page_lines(14));
    assert!(
        !short.iter().any(|line| line.contains("reason")),
        "empty policy reasons must not render a reason row"
    );
    assert!(
        with_reason
            .iter()
            .any(|line| line.contains("custom audit reason")),
        "non-empty reasons should still render"
    );
}

// Covers: every approval leads with its bare primary target (JSON argv for
// direct processes, then path, URL, or skill name) so the user sees what is
// being approved before any meta.
// Owner: tui approval layout
#[test]
fn approvals_lead_with_the_primary_target() {
    let cases = [
        (
            Operation::RunProcess {
                program: "/usr/bin/git".into(),
                args: vec!["status".into(), "--short".into()],
                shell_command: None,
                cwd: "/work".into(),
            },
            r#"["/usr/bin/git", "status", "--short"]"#,
        ),
        (write_path("src/main.rs"), "src/main.rs"),
        (
            Operation::Network {
                url: Some("https://example.test".into()),
            },
            "https://example.test",
        ),
        (
            Operation::LoadSkill {
                name: "demo-skill".into(),
                path: Some(PathBuf::from("/skills/demo/SKILL.md")),
            },
            "demo-skill",
        ),
    ];
    for (operation, primary) in cases {
        assert_eq!(details(&prompt(bash(), operation, ""))[0], primary);
    }
}

// Covers: host-provided tools are labeled in the title without burying the
// command/path primary body; built-ins stay unmarked.
// Owner: tui approval layout
#[test]
fn title_marks_host_provided_source_without_changing_primary() {
    let host_tool = |name: &str| ApprovalSource::HostTool { name: name.into() };
    let built_in = prompt(
        ApprovalSource::BuiltInTool {
            name: "workspace_patch".into(),
        },
        write_path("src/main.rs"),
        "",
    );
    let host = prompt(host_tool("workspace_patch"), write_path("src/main.rs"), "");
    let host_hostile = prompt(
        host_tool("evil\u{202e}tool"),
        shell("/work", "sh", "-c", "echo ok"),
        "",
    );

    assert_ne!(host.title, built_in.title);
    assert_eq!(
        host_hostile.title,
        "host evil\\u{202e}tool wants to run a command"
    );

    // Primary body stays the path/command; provenance lives only in the title.
    assert_eq!(details(&host), details(&built_in));
    assert_eq!(details(&host_hostile)[0], "echo ok");
}

// Covers: paging can reach a long command's suffix and its cwd meta, and an
// oversized offset clamps onto the last window.
// Owner: tui approval layout
#[test]
fn detail_paging_reaches_command_suffix_and_meta() {
    let width = 40;
    let viewport_height = 14;
    let frame = |offset| {
        line_text(
            &approval_frame_for_position(
                &prompt(bash(), long_process(), ""),
                Some(ApprovalChoice::Deny),
                offset,
                width,
                viewport_height,
                RequestKeys::Active,
            )
            .lines,
        )
    };

    let mut saw_suffix = false;
    let mut saw_cwd = false;
    let mut saw_earlier = false;
    for offset in 0..32 {
        let lines = frame(offset);
        saw_suffix |= lines
            .iter()
            .any(|line| line.contains("DANGEROUS_SUFFIX_INSPECTABLE"));
        saw_cwd |= lines.iter().any(|line| line.contains("cwd /work"));
        saw_earlier |= lines.iter().any(|line| line.contains("↑ earlier"));
        if saw_suffix && saw_cwd && saw_earlier {
            break;
        }
    }

    assert!(
        saw_suffix,
        "PageDown-style offsets must eventually reveal the command suffix"
    );
    assert!(
        saw_cwd,
        "PageDown-style offsets must eventually reveal compact cwd meta"
    );
    assert!(
        saw_earlier,
        "once scrolled past the head, the prompt should offer paging back"
    );

    let end = frame(10_000);
    assert!(
        end.iter()
            .any(|line| line.contains("DANGEROUS_SUFFIX_INSPECTABLE")),
        "oversized offsets should clamp onto the last detail window: {end:?}"
    );
    assert!(
        end.iter().any(|line| line.contains("↑ earlier")),
        "clamped end window on a short viewport should still offer paging back"
    );
}

// Covers: work that is allowed before the screen has shown its task to the end,
// also with keys faster than the screen; a refusal that has to wait for it; the
// history taking the keys that page through the task
// Owner: approval prompt
#[tokio::test]
async fn work_starts_only_once_its_task_was_shown_to_the_end() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut asked = bot_asks();
    let task: Vec<_> = (0..60).map(|line| format!("    step {line}")).collect();
    asked.details.primary.extend(task);
    let mut screen = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut press = |app: &mut App, key: KeyEvent| {
        assert!(!app.handle_history_key(key, &mut screen).unwrap());
        let height = app.request_viewport_height(80, 24);
        app.handle_approval_key(key, 80, height).unwrap();
    };

    let mut app = crate::tui::tests::test_app();
    let (reply, mut decision) = tokio::sync::oneshot::channel();
    app.open_replying_approval(asked.clone(), reply).await;
    let mut shown = String::new();
    let mut frame = |app: &mut App| {
        terminal.draw(|frame| app.draw(frame)).unwrap();
        shown += &terminal.backend().to_string();
        shown.contains("step 59")
    };
    assert!(!frame(&mut app));
    app.go_to_request();
    press(&mut app, KeyCode::Down.into());
    // Each round shows at least one new line of the 60.
    let is_shown = (0..60).any(|_| {
        press(&mut app, KeyCode::Enter.into());
        assert_eq!(decision.try_recv().ok(), None);
        press(&mut app, KeyCode::PageDown.into());
        press(
            &mut app,
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT),
        );
        frame(&mut app)
    });
    assert!(is_shown);
    for line in 0..60 {
        assert!(shown.contains(&format!("step {line} ")), "step {line}");
    }
    press(&mut app, KeyCode::Enter.into());
    assert_eq!(decision.try_recv().ok(), Some(ApprovalDecision::AllowOnce));

    let (reply, mut decision) = tokio::sync::oneshot::channel();
    app.open_replying_approval(asked, reply).await;
    app.go_to_request();
    app.click_approval_choice(ApprovalChoice::AllowOnce, ChoiceClick::Double);
    assert_eq!(decision.try_recv().ok(), None);
    app.click_approval_choice(ApprovalChoice::Deny, ChoiceClick::Double);
    assert!(decision.try_recv().is_ok());
}

// Covers: a jump in the history that answers an approval, or that does nothing
// during a turn; one bound to a key of the approval, named as if it worked
// Owner: approval prompt
#[tokio::test]
async fn jumps_leave_the_approval_and_its_own_keys_alone() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut jump_with = |binding: &str, is_during_turn: bool| {
        let binding: rho_sessions::keybindings::KeyBinding = binding.parse().unwrap();
        let mut app = crate::tui::tests::test_app();
        app.info.runtime.keybindings.jump_to_bottom = binding.clone();
        let (reply, mut decision) = tokio::sync::oneshot::channel();
        let composer = ApprovalComposer::new(bot_asks(), reply);
        app.input_ui.set_composer(ComposerMode::Approval(composer));
        // More than a page, so that paging doesn't reach the end.
        app.insert_entry(&crate::tui::Entry::Notice("line\n".repeat(100)));
        app.history.scroll_chrome_mut().restore(HistoryScroll::Top);
        let chip = app.jump_to_bottom_text(80, app.jump_chip_state());

        // Between turns the history is asked first.
        let key = binding.key();
        if is_during_turn || !app.handle_history_key(key, &mut terminal).unwrap() {
            assert!(app.handle_approval_key_on(key, &mut terminal).unwrap());
        }
        let is_at_end = app.history.scroll() == HistoryScroll::Bottom;
        (chip, is_at_end, decision.try_recv().is_ok())
    };
    for is_during_turn in [false, true] {
        for binding in ["ctrl+end", "ctrl+enter", "shift+pagedown"] {
            let chip = format!("↓ approval needed  {binding}");
            assert_eq!(jump_with(binding, is_during_turn), (chip, true, false));
        }
        for own in ["pagedown", "enter"] {
            let (chip, is_at_end, _) = jump_with(own, is_during_turn);
            assert_eq!((chip.as_str(), is_at_end), ("↓ approval needed", false));
        }
    }
}

#[test]
fn escapes_unicode_format_controls_in_all_security_sensitive_fields() {
    let process = prompt(
        ApprovalSource::BuiltInTool {
            name: "ba\u{2066}sh".into(),
        },
        shell(
            "/work\u{202e}space",
            "sh\u{2066}",
            "-c\u{200f}",
            "echo safe\u{200f}danger",
        ),
        "",
    );
    let shown = details(&process).join("\n");

    assert_eq!(process.title, "ba\\u{2066}sh wants to run a command");
    assert!(shown.contains("/work\\u{202e}space"));
    assert!(shown.contains("echo safe\\u{200f}danger"));
    assert!(shown.contains("sh\\u{2066}"));
    assert!(shown.contains("-c\\u{200f}"));

    let path = prompt(bash(), write_path("safe\u{202e}txt"), "");
    assert!(details(&path)[0].contains("safe\\u{202e}txt"));

    assert_eq!(
        format_direct_invocation(
            std::path::Path::new("tool\u{2066}"),
            &["arg\u{200f}".into(), "tail\u{202e}".into()]
        ),
        r#"["tool\u{2066}", "arg\u{200f}", "tail\u{202e}"]"#
    );
}
