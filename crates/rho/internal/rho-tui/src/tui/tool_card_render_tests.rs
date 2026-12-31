use std::time::Duration;

use pretty_assertions::assert_eq;
use rho_protocol::display::{
    DiffRow, DiffRowKind, ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader,
};

use super::{card_is_toggleable, live_shell_elapsed, push_tool_card};
use crate::tui::{
    syntax::{reset_highlight_line_calls, take_highlight_line_calls, warm_syntax_set},
    theme::{SyntaxRole, Theme},
    ToolEntry,
};

fn line_text(line: &ratatui::text::Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn render(card: &ToolCard, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    push_tool_card(
        &mut lines, card, width, /*max_tool_output_lines*/ 32, /*expanded*/ true,
        /*live_elapsed*/ None,
    );
    lines.into_iter().map(|line| line_text(&line)).collect()
}

// Covers: wrapped fact rows keep a tree stem so long child text stays tied to the trunk.
// Owner: pure TUI layout
#[test]
fn mid_fact_wrap_keeps_box_stem_before_later_sibling() {
    let mut card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::Web,
        ToolHeader::call("x_search", None),
    );
    card.push_fact(ToolFact::Text {
        text: "Cerebras (5.6 OR o3) coming or release soon".into(),
    });
    card.push_fact(ToolFact::Meta {
        text: "finished".into(),
    });

    let lines = render(&card, 28);
    assert_eq!(lines[0], "✓ x_search");
    assert!(
        lines[1].starts_with("  ├ "),
        "first fact row should branch: {:?}",
        lines
    );
    assert!(
        lines.iter().any(|line| line.starts_with("  │ ")),
        "wrapped mid fact should extend with │: {:?}",
        lines
    );
    assert_eq!(lines.last().map(String::as_str), Some("  └ finished"));
}

// Covers: last fact wrap must not leave a dangling │ under └.
// Owner: pure TUI layout
#[test]
fn last_fact_wrap_uses_space_hang_not_stem() {
    let mut card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::Web,
        ToolHeader::call("x_search", None),
    );
    card.push_fact(ToolFact::Text {
        text: "only child query that needs several wraps at this width".into(),
    });

    let lines = render(&card, 24);
    assert!(
        lines[1].starts_with("  └ "),
        "sole fact should be last branch: {:?}",
        lines
    );
    let continuations: Vec<_> = lines.iter().skip(2).collect();
    assert!(
        !continuations.is_empty(),
        "expected wrap continuations: {:?}",
        lines
    );
    for line in continuations {
        assert!(
            line.starts_with("    ") && !line.starts_with("  │ "),
            "last-child wrap must hang with spaces: {:?}",
            lines
        );
    }
}

// Covers: multi-file File headers keep a continuous trunk through body rows so
// section branches read as one tree (│ under mid files, hang under the last).
// Owner: pure TUI layout
#[test]
fn multi_file_diff_connects_body_under_section_headers() {
    let card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::FileDiff,
        ToolHeader::call("edit", Some("2 files".into())),
    )
    .with_body(ToolBody::Diff(vec![
        DiffRow::file_header("a.txt", Some((1, 1))),
        DiffRow::new(DiffRowKind::Added, Some(1), "A"),
        DiffRow::file_header("b.txt", Some((0, 1))),
        DiffRow::new(DiffRowKind::Removed, Some(1), "B"),
    ]));

    let lines = render(&card, 40);
    assert_eq!(lines[0], "✓ edit(2 files)");
    assert!(
        lines[1].starts_with("  ├ ")
            && lines[1].contains("+1 -1 lines")
            && lines[1].contains("a.txt"),
        "first file section should mid-branch: {:?}",
        lines
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("  │ ") && line.contains("A")),
        "body under first file must keep trunk stem: {:?}",
        lines
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("  └ ") && line.contains("b.txt")),
        "last file section should end-branch: {:?}",
        lines
    );
    assert!(
        lines.iter().any(|line| {
            line.contains("B") && line.starts_with("    ") && !line.starts_with("  │ ")
        }),
        "body under last file must hang without stem: {:?}",
        lines
    );
}

// Covers: a diff's file heading was measured without its counts, and a note
// without its word wrap, so a card they made one row too tall could not expand
// Owner: pure TUI layout
#[test]
fn a_card_cut_by_a_wrapped_heading_or_note_can_expand() {
    let width = 40;
    for first in [
        DiffRow::file_header("a/path/of/thirty/columns/x.txt", Some((1, 0))),
        // 36 columns fit: cut at the width this takes 2 rows, by words 3.
        DiffRow::new(
            DiffRowKind::Meta,
            None,
            format!("{} {} {}", "a".repeat(20), "b".repeat(20), "c".repeat(20)),
        ),
    ] {
        let card = ToolCard::new(
            ToolCardStatus::Ok,
            ToolFamily::FileDiff,
            ToolHeader::call("apply_patch", Some("2 files".into())),
        )
        .with_body(ToolBody::Diff(vec![
            first,
            DiffRow::new(DiffRowKind::Added, Some(1), "A"),
        ]));

        let children = render(&card, width).len() - 1;
        assert!(card_is_toggleable(&card, width, children - 1), "{card:?}");
        assert!(!card_is_toggleable(&card, width, children), "{card:?}");
    }
}

// Covers: fact wrap prefers whitespace over hard mid-word cuts (same as headers).
// Owner: pure TUI layout
#[test]
fn fact_wrap_breaks_on_whitespace() {
    let mut card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::Default,
        ToolHeader::call("tool", None),
    );
    card.push_fact(ToolFact::Text {
        text: "one two three four".into(),
    });

    // prefix "  └ " is 4 cols; content width 10.
    // Soft wrap: "one two" / "three four". Hard wrap would cut "three".
    let lines = render(&card, 14);
    let joined = lines.join("\n");
    assert!(
        !joined.contains("one two th"),
        "must not hard-split inside 'three': {:?}",
        lines
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("three four") || line.ends_with("three")),
        "expected whitespace-bounded wrap rows: {:?}",
        lines
    );
}

// Covers: plain body lines wrap at whitespace like facts, so prose and JSON
// do not split mid-word; an unbroken run longer than the width still splits.
// Owner: pure TUI layout
#[test]
fn body_wrap_breaks_on_whitespace() {
    let card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::Default,
        ToolHeader::call("tool", None),
    )
    .with_body(ToolBody::Lines(vec![
        "alpha beta gamma".into(),
        "abcdefghijklmn".into(),
    ]));

    // Body indent "    " is 4 cols; content width 10.
    let body: Vec<String> = render(&card, 14)
        .into_iter()
        .skip(1)
        .map(|line| line.trim_end().to_string())
        .collect();
    assert_eq!(
        body,
        ["    alpha beta", "    gamma", "    abcdefghij", "    klmn"]
    );
}

// Covers: wash reaches number/content/pad; sign uses chrome.sign; context clear
// Owner: pure TUI (tool card diff layout). Chrome mapping lives in theme_tests.
#[test]
fn file_diff_rows_apply_soft_wash_with_fg_signs() {
    Theme::apply_committed("terminal");
    Theme::apply_committed("one-half-dark");

    let card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::FileDiff,
        ToolHeader::call("edit", Some("notes.txt".into())),
    )
    .with_body(ToolBody::Diff(vec![
        DiffRow::new(DiffRowKind::Removed, Some(1), "old_line();"),
        DiffRow::new(DiffRowKind::Added, Some(1), "new_line();"),
        DiffRow::new(DiffRowKind::Context, Some(2), "keep();"),
    ]));

    let mut lines = Vec::new();
    push_tool_card(
        &mut lines, &card, /*width*/ 80, /*max_tool_output_lines*/ 32,
        /*expanded*/ true, /*live_elapsed*/ None,
    );

    let removed = lines
        .iter()
        .find(|line| {
            line.spans
                .iter()
                .any(|span| span.content.contains("old_line"))
        })
        .expect("removed row");
    let added = lines
        .iter()
        .find(|line| {
            line.spans
                .iter()
                .any(|span| span.content.contains("new_line"))
        })
        .expect("added row");
    let context = lines
        .iter()
        .find(|line| line.spans.iter().any(|span| span.content.contains("keep")))
        .expect("context row");

    let add = Theme::tool_diff_chrome(DiffRowKind::Added);
    let del = Theme::tool_diff_chrome(DiffRowKind::Removed);
    let add_wash = add.sign.bg.expect("add wash");
    let del_wash = del.sign.bg.expect("del wash");

    assert!(
        removed
            .spans
            .iter()
            .any(|span| span.content.as_ref() == "-" && span.style == del.sign),
        "removed sign: {:?}",
        removed.spans
    );
    assert!(
        added
            .spans
            .iter()
            .any(|span| span.content.as_ref() == "+" && span.style == add.sign),
        "added sign: {:?}",
        added.spans
    );
    assert!(
        removed.spans.iter().any(|span| {
            span.content.contains("old_line")
                && span.style.bg == Some(del_wash)
                && span.style.fg == Theme::text().fg
        }),
        "removed content wash: {:?}",
        removed.spans
    );
    assert!(
        added.spans.iter().any(|span| {
            span.content.contains("new_line")
                && span.style.bg == Some(add_wash)
                && span.style.fg == Theme::text().fg
        }),
        "added content wash: {:?}",
        added.spans
    );
    assert!(
        removed
            .spans
            .iter()
            .any(|span| span.content.contains('1') && span.style.bg == Some(del_wash)),
        "removed number wash: {:?}",
        removed.spans
    );
    assert!(
        added
            .spans
            .iter()
            .any(|span| span.content.contains('1') && span.style.bg == Some(add_wash)),
        "added number wash: {:?}",
        added.spans
    );
    assert!(
        context.spans.iter().all(|span| span.style.bg.is_none()),
        "context must not wash: {:?}",
        context.spans
    );

    Theme::apply_committed("terminal");
}

// Covers: syntax roles must not drop the add/remove wash on unhighlighted tokens
// Owner: pure TUI (tool card diff highlighting)
#[test]
fn file_diff_syntax_tokens_keep_row_wash() {
    crate::tui::syntax::warm_syntax_set();
    Theme::apply_committed("terminal");
    Theme::apply_committed("one-half-dark");

    let card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::FileDiff,
        ToolHeader::call("write", Some("src/lib.rs".into())),
    )
    .with_body(ToolBody::Diff(vec![DiffRow::new(
        DiffRowKind::Added,
        Some(1),
        "let answer = 42; // note",
    )]));

    let mut lines = Vec::new();
    push_tool_card(
        &mut lines, &card, /*width*/ 80, /*max_tool_output_lines*/ 32,
        /*expanded*/ true, /*live_elapsed*/ None,
    );
    let body = lines
        .iter()
        .find(|line| line.spans.iter().any(|span| span.content.contains("let")))
        .expect("diff body row");
    let add = Theme::tool_diff_chrome(DiffRowKind::Added);
    let wash = add.plain().bg.expect("scheme wash");

    assert!(
        body.spans.iter().any(|span| {
            span.content.contains("let")
                && span.style.fg == Theme::syntax(SyntaxRole::Keyword).fg
                && span.style.bg == Some(wash)
        }),
        "keyword must keep wash: {:?}",
        body.spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style))
            .collect::<Vec<_>>()
    );
    assert!(
        body.spans.iter().any(|span| {
            span.content.contains("answer")
                && span.style.fg == Theme::text().fg
                && span.style.bg == Some(wash)
        }),
        "unhighlighted tokens must sit on the wash: {:?}",
        body.spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style))
            .collect::<Vec<_>>()
    );

    Theme::apply_committed("terminal");
}

fn large_rust_diff_card(lines: usize) -> ToolCard {
    let rows = (1..=lines)
        .map(|i| {
            DiffRow::new(
                DiffRowKind::Added,
                Some(i as u32),
                format!("let value_{i} = {i}; // line {i}"),
            )
        })
        .collect();
    ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::FileDiff,
        ToolHeader::call("write", Some("src/big.rs".into())),
    )
    .with_body(ToolBody::Diff(rows))
}

// Covers: collapsed paint must not language-highlight the whole write body
// Owner: pure unit (tool card highlight budget)
#[test]
fn collapsed_diff_paint_highlights_only_budget_rows() {
    warm_syntax_set();
    let card = large_rust_diff_card(200);
    let budget = 10usize;

    reset_highlight_line_calls();
    let mut collapsed = Vec::new();
    push_tool_card(
        &mut collapsed,
        &card,
        /*width*/ 100,
        budget,
        /*expanded*/ false,
        /*live_elapsed*/ None,
    );
    let collapsed_calls = take_highlight_line_calls();

    reset_highlight_line_calls();
    let mut expanded = Vec::new();
    push_tool_card(
        &mut expanded,
        &card,
        /*width*/ 100,
        budget,
        /*expanded*/ true,
        /*live_elapsed*/ None,
    );
    let expanded_calls = take_highlight_line_calls();

    assert!(
        collapsed_calls <= budget + 2,
        "collapsed should paint ~budget lines, got {collapsed_calls}"
    );
    assert!(
        expanded_calls >= 150,
        "expanded should paint most of the body, got {expanded_calls}"
    );
    assert!(
        collapsed_calls * 5 < expanded_calls,
        "collapsed ({collapsed_calls}) should be much cheaper than expanded ({expanded_calls})"
    );
}

// Covers: toggle check must not run syntect
// Owner: pure unit (tool card toggle estimate)
#[test]
fn toggle_check_does_not_highlight() {
    warm_syntax_set();
    let card = large_rust_diff_card(120);
    reset_highlight_line_calls();
    assert!(card_is_toggleable(
        &card, /*width*/ 100, /*max_tool_output_lines*/ 10,
    ));
    assert_eq!(
        take_highlight_line_calls(),
        0,
        "toggle check must stay highlight-free"
    );
}

// Covers: grep body gets language roles and match overlay from its search query
// Owner: pure TUI (grep search highlight)
#[test]
fn grep_body_highlights_language_and_match() {
    crate::tui::syntax::warm_syntax_set();
    // Styles are derived from the theme at paint time and re-derived at assert
    // time; hold the lock so theme-switching tests cannot flip them in between.
    let card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::FileCommand,
        ToolHeader::call("grep", Some("answer, src".into())),
    )
    .with_body(ToolBody::Search {
        pattern: "answer".into(),
        literal: false,
        case_sensitive: true,
        lines: vec![
            "src/lib.rs".into(),
            "1 | let answer = 42;".into(),
            "1 matches in 1 file".into(),
        ],
    });

    let mut lines = Vec::new();
    push_tool_card(
        &mut lines, &card, /*width*/ 80, /*max_tool_output_lines*/ 32,
        /*expanded*/ true, /*live_elapsed*/ None,
    );
    let body = lines
        .iter()
        .find(|line| line.spans.iter().any(|span| span.content.contains("let")))
        .expect("grep content row");
    assert!(
        body.spans.iter().any(|span| {
            span.content.contains("let") && span.style == Theme::syntax(SyntaxRole::Keyword)
        }),
        "expected rust keyword: {:?}",
        body.spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style))
            .collect::<Vec<_>>()
    );
    assert!(
        body.spans.iter().any(|span| {
            span.content.as_ref() == "answer" && span.style == Theme::search_match(Theme::text())
        }),
        "expected match overlay: {:?}",
        body.spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style))
            .collect::<Vec<_>>()
    );
}

// Covers: Bash and PowerShell tool commands use their shell grammar in the card header.
// Owner: pure TUI (styled header rendering cannot be observed through PTY screen text)
#[test]
fn shell_headers_highlight_commands_by_prompt_dialect() {
    crate::tui::syntax::warm_syntax_set();
    Theme::apply_committed("terminal");

    for (prompt, command, token, role) in [
        (
            "$",
            "if true; then echo \"hello\"; fi # note",
            "if",
            SyntaxRole::Keyword,
        ),
        (
            "PS",
            "Write-Output \"hello\" # note",
            "Write-Output",
            SyntaxRole::Function,
        ),
    ] {
        let card = ToolCard::new(
            ToolCardStatus::Ok,
            ToolFamily::FileCommand,
            ToolHeader::shell(prompt, Some(command.into())),
        );
        let mut lines = Vec::new();
        push_tool_card(
            &mut lines, &card, /*width*/ 100, /*max_tool_output_lines*/ 32,
            /*expanded*/ true, /*live_elapsed*/ None,
        );
        let header = &lines[0];

        assert_eq!(line_text(header), format!("✓ {prompt} {command}"));
        assert!(
            header.spans.iter().any(|span| {
                span.content.as_ref() == token && span.style == Theme::syntax(role)
            }),
            "expected {prompt} token highlight: {:?}",
            header
                .spans
                .iter()
                .map(|span| (span.content.as_ref(), span.style))
                .collect::<Vec<_>>()
        );
    }
}

// Covers: running shell cards fold the live elapsed clock into the timeout fact
// Owner: pure unit (tool card elapsed rewrite)
#[test]
fn push_tool_card_paints_live_elapsed_into_timeout_fact() {
    let mut card = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::FileCommand,
        ToolHeader::shell("$", Some("sleep 1".into())),
    );
    card.push_fact(ToolFact::Timeout { seconds: Some(30) });
    card.push_fact(ToolFact::Timeout { seconds: None });

    let lines = render_with_elapsed(&card, 60, Some(Duration::from_millis(1_200)));
    assert!(
        lines.iter().any(|line| line.contains("timeout 30s · 1.2s")),
        "running shell must paint the elapsed clock: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("timeout none · 1.2s")),
        "both timeout facts carry the clock: {lines:?}"
    );

    let without_clock = render_with_elapsed(&card, 60, None);
    assert!(
        without_clock.iter().all(|line| !line.contains("· 1.2s")),
        "no live clock must leave the facts untouched: {without_clock:?}"
    );
}

fn render_with_elapsed(card: &ToolCard, width: usize, elapsed: Option<Duration>) -> Vec<String> {
    let mut lines = Vec::new();
    push_tool_card(
        &mut lines, card, width, /*max_tool_output_lines*/ 32, /*expanded*/ true, elapsed,
    );
    lines.into_iter().map(|line| line_text(&line)).collect()
}

// Covers: only running shell cards expose a live elapsed clock
// Owner: pure unit (tool entry elapsed gate)
#[test]
fn live_shell_elapsed_requires_shell_header_and_running_status() {
    let started = std::time::Instant::now() - Duration::from_millis(250);
    let shell = ToolHeader::shell("$", Some("sleep 1".into()));
    for (header, status, expected) in [
        (shell.clone(), ToolCardStatus::Running, true),
        (shell.clone(), ToolCardStatus::Ok, false),
        (shell, ToolCardStatus::Error, false),
        (
            ToolHeader::call("read_file", Some("a.rs".into())),
            ToolCardStatus::Running,
            false,
        ),
    ] {
        let entry = ToolEntry::new(
            ToolCard::new(status, ToolFamily::FileCommand, header),
            false,
            None,
            Some(started),
        );
        assert_eq!(live_shell_elapsed(&entry).is_some(), expected);
    }
}

// Covers: a folded shell card keeps the end of its output, and the rows it
// shows and counts as hidden add up to the whole
// Owner: pure TUI layout
#[test]
fn folded_shell_card_keeps_start_and_end_of_output() {
    let shell = || ToolHeader::shell("$", Some("make".into()));
    let read = || ToolHeader::call("read_file", Some("a.rs".into()));
    let cases: [(ToolHeader, usize, usize, &[&str]); 7] = [
        // Everything fits.
        (shell(), 3, 3, &["r1", "r2", "r3"]),
        (
            shell(),
            20,
            8,
            &[
                "r1",
                "r2",
                "... 12 more lines",
                "r15",
                "r16",
                "r17",
                "r18",
                "r19",
                "r20",
            ],
        ),
        (shell(), 5, 4, &["r1", "... 1 more line", "r3", "r4", "r5"]),
        // Too few rows for both: the end wins.
        (shell(), 9, 3, &["... 6 earlier lines", "r7", "r8", "r9"]),
        (shell(), 9, 1, &["... 8 earlier lines", "r9"]),
        // Other cards read from the start.
        (read(), 9, 3, &["r1", "r2", "r3", "... 6 more lines"]),
        (read(), 9, 1, &["r1", "... 8 more lines"]),
    ];
    for (header, rows, budget, want) in cases {
        let mut card = ToolCard::new(ToolCardStatus::Ok, ToolFamily::FileCommand, header);
        card.body = ToolBody::Lines((1..=rows).map(|row| format!("r{row}")).collect());
        let mut lines = Vec::new();
        push_tool_card(
            &mut lines, &card, 40, budget, /*expanded*/ false, /*live_elapsed*/ None,
        );
        let shown: Vec<String> = lines
            .iter()
            .map(|line| line_text(line).trim().to_string())
            .skip(1)
            .collect();
        assert_eq!(shown, want, "{rows} rows, {budget} kept");
    }
}
