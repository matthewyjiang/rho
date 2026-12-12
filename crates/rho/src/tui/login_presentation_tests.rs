use crossterm::event::MouseEventKind;
use ratatui::{backend::TestBackend, layout::Rect, Terminal};
use rho_providers::auth::login_prompt::LoginPrompt;

use super::super::{
    theme::Theme, ComposerMode, PendingLoginComposer, PendingLoginFinish, PendingLoginStage,
};
use super::login_composer_view;
use crate::tui::tests::test_app;
use pretty_assertions::assert_eq;

fn pending(prompt: LoginPrompt) -> PendingLoginComposer {
    PendingLoginComposer {
        label: "Codex".into(),
        stage: PendingLoginStage::Prompted {
            prompt,
            finish: PendingLoginFinish::ProviderCallback,
        },
    }
}

fn device_prompt() -> LoginPrompt {
    LoginPrompt::device_code(
        "https://auth.example/device",
        "WD4E-T6MC",
        Some("https://auth.example/device?user_code=WD4E-T6MC".into()),
        "Visit this URL and enter the code.",
    )
}

fn device_pending() -> PendingLoginComposer {
    pending(device_prompt())
}

// Covers: copy hit-testing uses the painted origin and composer_start, not line==row
// Owner: login presentation
#[test]
fn copy_hit_uses_painted_origin_for_scrolled_session_and_setup() {
    let pending = device_pending();
    let view = login_composer_view(&pending, 80, /*hovered*/ false);
    let hit = view.copy_hit.expect("copy button row");
    let copy_col = (hit.columns.start + 1) as u16;
    let url = "https://auth.example/device?user_code=WD4E-T6MC";

    let cases = [
        (
            "scrolled session",
            Rect {
                x: 0,
                y: 10,
                width: 80,
                height: 4,
            },
            2,
        ),
        (
            "setup body offset",
            Rect {
                x: 6,
                y: 9,
                width: 80,
                height: 12,
            },
            0,
        ),
    ];

    for (label, origin, start) in cases {
        let painted_row = origin
            .y
            .saturating_add(hit.row.saturating_sub(start) as u16);
        pretty_assertions::assert_eq!(
            hit.text_at(origin, start, origin.x + copy_col, painted_row),
            Some(url),
            "{label} painted origin"
        );
        pretty_assertions::assert_eq!(
            hit.text_at(origin, start, copy_col, hit.row as u16),
            None,
            "{label} naive line-as-row must miss"
        );
    }
}

// Covers: persisted transcript notices must not include the device code
// Owner: login presentation
#[test]
fn transcript_notice_omits_device_code() {
    let lines = super::notice_lines("Codex", &device_prompt());
    assert!(
        lines
            .iter()
            .any(|line| line == "https://auth.example/device"),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|line| !line.contains("WD4E-T6MC")),
        "{lines:?}"
    );
}

// Covers: session composer copy uses layout.composer plus composer_start
// Owner: login presentation
#[test]
fn session_copy_button_hits_composer_layout() {
    let mut app = test_app();
    app.input_ui
        .set_composer(ComposerMode::InteractivePending(device_pending()));
    let area = Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    };
    let ctx = app.frame_context(area);
    let hit = ctx.composer.copy_hit.expect("copy button");
    let column = ctx
        .layout
        .composer
        .x
        .saturating_add(hit.columns.start as u16 + 1);
    let row = ctx
        .layout
        .composer
        .y
        .saturating_add(hit.row.saturating_sub(ctx.layout.composer_start) as u16);
    pretty_assertions::assert_eq!(
        app.composer_copy_text_at(area, column, row).as_deref(),
        Some("https://auth.example/device?user_code=WD4E-T6MC")
    );
}

fn copy_span_style(
    lines: &[ratatui::text::Line<'_>],
    hit: &crate::tui::copy_interaction::CopyHit,
) -> ratatui::style::Style {
    lines
        .get(hit.row)
        .and_then(|line| line.spans.last())
        .expect("copy span")
        .style
}

// Covers: moving onto the session login COPY button highlights it; moving off clears it
// Owner: login presentation
#[test]
fn session_copy_button_hover_follows_pointer() {
    let mut app = test_app();
    app.input_ui
        .set_composer(ComposerMode::InteractivePending(device_pending()));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let area = Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    };
    let ctx = app.frame_context(area);
    let hit = ctx.composer.copy_hit.clone().expect("copy button");
    let column = ctx
        .layout
        .composer
        .x
        .saturating_add(hit.columns.start as u16 + 1);
    let on_row = ctx
        .layout
        .composer
        .y
        .saturating_add(hit.row.saturating_sub(ctx.layout.composer_start) as u16);
    let off_column = ctx.layout.composer.x;
    let off_row = ctx.layout.composer.y;
    let width = ctx.layout.composer.width as usize;
    let height = ctx.layout.composer.height as usize;

    app.handle_mouse_event(MouseEventKind::Moved, column, on_row, &mut terminal)
        .unwrap();
    pretty_assertions::assert_eq!(app.input_ui.hovered_composer_copy(), true);
    pretty_assertions::assert_eq!(
        copy_span_style(&app.composer_frame(width, height).lines, &hit),
        Theme::markdown_code_copy_button(/*hovered*/ true)
    );

    app.handle_mouse_event(MouseEventKind::Moved, off_column, off_row, &mut terminal)
        .unwrap();
    pretty_assertions::assert_eq!(app.input_ui.hovered_composer_copy(), false);
    pretty_assertions::assert_eq!(
        copy_span_style(&app.composer_frame(width, height).lines, &hit),
        Theme::markdown_code_copy_button(/*hovered*/ false)
    );
}

// Covers: ending pending login must drop COPY hover so it cannot stick on the next composer
// Owner: login presentation
#[test]
fn login_copy_hover_clears_when_pending_login_ends() {
    let mut app = test_app();
    app.input_ui
        .set_composer(ComposerMode::InteractivePending(device_pending()));
    app.input_ui.set_hovered_composer_copy(true);
    app.input_ui.set_composer(ComposerMode::Input);
    pretty_assertions::assert_eq!(app.input_ui.hovered_composer_copy(), false);
}

// Covers: an MCP sign-in holds the composer before the daemon has its
// prompt; that composer must say how to cancel and offer no URL to copy.
// Owner: login presentation
#[test]
fn a_login_without_its_prompt_yet_offers_only_cancel() {
    let pending = PendingLoginComposer {
        label: "MCP server upsy".into(),
        stage: PendingLoginStage::Preparing,
    };

    let view = login_composer_view(&pending, 80, /*hovered*/ false);

    let lines: Vec<String> = view.lines.iter().map(|line| line.to_string()).collect();
    pretty_assertions::assert_eq!(
        lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>(),
        ["starting MCP server upsy login", "Esc cancel"]
    );
    assert!(view.copy_hit.is_none());
}

// Covers: a login whose browser must come back to a loopback listener
// here (an MCP sign-in's, Codex's, OpenRouter's) cannot finish in another
// machine's browser, so when this process opened none, "open this URL on
// any machine" would mislead; the composer names this machine and the
// port to forward, its command on a line of its own so an 80-column
// terminal keeps it. A redirect elsewhere keeps the plain note.
// Owner: login presentation
#[test]
fn a_loopback_callback_names_this_machine_when_no_browser_opened() {
    let notes = |url: &str| {
        let prompt = LoginPrompt::browser_flow(url, "Sign in.")
            .with_browser(rho_providers::auth::browser::BrowserOpen::Skipped);
        let lines: Vec<String> = login_composer_view(&pending(prompt), 80, /*hovered*/ false)
            .lines
            .iter()
            .map(|line| line.to_string().trim_end().to_owned())
            .collect();
        // Between the URL and the key hint.
        lines[3..lines.len() - 1].to_vec()
    };

    assert_eq!(
        notes("https://auth.example/authorize?redirect_uri=https%3A%2F%2Fauth.example%2Fdone"),
        ["open this URL on any machine"]
    );
    for (parameter, host) in [
        ("redirect_uri", "127.0.0.1"),
        ("redirect_uri", "[::1]"),
        ("callback_url", "localhost"),
    ] {
        let mut url = url::Url::parse("https://example.org/auth").unwrap();
        url.query_pairs_mut()
            .append_pair(parameter, &format!("http://{host}:41234/callback"));
        assert_eq!(
            notes(url.as_str()),
            [
                "open on this machine, or run on the browser machine (HOST = this SSH host):"
                    .to_owned(),
                format!(r#"ssh -N -L "41234:{host}:41234" HOST"#),
            ]
        );
    }
}
