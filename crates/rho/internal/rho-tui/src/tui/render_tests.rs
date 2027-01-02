use super::*;
use crate::tui::{
    picker::{align_badges, PickerDetail},
    PickerBadge, PickerBadgeTone, PickerItem, UiPicker,
};
use pretty_assertions::assert_eq;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

fn line_text(line: &Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn display_width_ignores_control_characters_filtered_by_ratatui() {
    assert_eq!(display_width("left\tright"), 9);
    assert_eq!(display_width("left\rright"), 9);
    assert_eq!(display_width("left\u{1b}right"), 9);
}

// Covers: advancing styled-wrap cursors must not drop UTF-8, empty spans, or
// style boundaries. Pure layout logic; PTY text cannot observe span identity.
#[test]
fn styled_hard_wrap_preserves_byte_slices_and_styles() {
    let style = Style::default().add_modifier(Modifier::BOLD);
    for parts in [
        vec!["", ""],
        vec!["ab", "", "cdef", "gh"],
        vec!["界", "λ🙂", "e\u{301}", "\tend"],
    ] {
        let spans: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(index, text)| {
                Span::styled(
                    text.to_string(),
                    if index % 2 == 0 {
                        style
                    } else {
                        Style::default()
                    },
                )
            })
            .collect();
        let text = parts.concat();
        for width in [0, 1, 2, 3, 8, 80] {
            let expected: Vec<_> = hard_wrap_ranges(&text, width)
                .into_iter()
                .map(|range| {
                    let row = slice_spans_by_bytes(&spans, range.start, range.end);
                    if row.is_empty() {
                        vec![Span::styled(String::new(), style)]
                    } else {
                        row
                    }
                })
                .collect();
            assert_eq!(
                hard_wrap_styled_spans(&text, &spans, width, style),
                expected
            );
        }
    }
}

// Covers: end truncation must keep its display-width and one-line output contract.
// Owner: pure TUI layout policy.
#[test]
fn truncate_one_line_matches_expected_outputs() {
    let cases = [
        ("zero width", "abc", 0, ""),
        ("width one", "abc", 1, "…"),
        ("empty", "", 4, ""),
        ("ASCII exact fit", "abc", 3, "abc"),
        ("ASCII truncation", "abcdef", 4, "abc…"),
        ("wide exact fit", "界a", 3, "界a"),
        ("wide truncation", "界ab", 3, "界…"),
        ("combining exact fit", "e\u{301}x", 2, "e\u{301}x"),
        ("combining truncation", "e\u{301}xy", 2, "e\u{301}…"),
        ("emoji selector truncation", "❤️ab", 3, "❤️…"),
        ("joined emoji truncation", "👨‍👩‍👧‍👦ab", 3, "👨‍👩‍👧‍👦…"),
        ("indivisible emoji", "❤️ab", 2, "…"),
        ("one newline", "ab\ncd", 5, "ab cd"),
        ("multiple newlines", "a\n\nbc", 4, "a  …"),
    ];

    for (name, text, width, expected) in cases {
        assert_eq!(truncate_one_line(text, width), expected, "{name}");
    }
}

// Covers: a long title in a list is cut although its second row has room, or
// takes a third one.
// Owner: pure logic.
#[test]
fn a_title_takes_two_rows_at_most() {
    for (title, rows) in [
        ("Short title", vec!["Short title"]),
        (
            "Stop dropping the first",
            vec!["Stop dropping", "the first"],
        ),
        (
            "Stop dropping the first token",
            vec!["Stop dropping", "the first tok…"],
        ),
        ("Two\nlines", vec!["Two lines"]),
        ("", vec![""]),
    ] {
        assert_eq!(title_rows(title, /*width*/ 14), rows, "{title:?}");
    }
}

// Covers: front truncation must keep its display-width and one-line output contract.
// Owner: pure TUI layout policy.
#[test]
fn truncate_keep_end_matches_expected_outputs() {
    let cases = [
        ("zero width", "abc", 0, ""),
        ("width one", "abc", 1, "…"),
        ("empty", "", 4, ""),
        ("ASCII exact fit", "abc", 3, "abc"),
        ("ASCII truncation", "abcdef", 4, "…def"),
        ("wide exact fit", "a界", 3, "a界"),
        ("wide truncation", "ab界", 3, "…界"),
        ("combining exact fit", "be\u{301}", 2, "be\u{301}"),
        ("combining truncation", "xabe\u{301}", 3, "…be\u{301}"),
        ("emoji selector truncation", "ab❤️", 3, "…❤️"),
        ("joined emoji truncation", "ab👨‍👩‍👧‍👦", 3, "…👨‍👩‍👧‍👦"),
        ("indivisible emoji", "ab❤️", 2, "…"),
        ("one newline", "ab\ncd", 5, "ab cd"),
        ("multiple newlines", "a\n\nbc", 4, "… bc"),
    ];

    for (name, text, width, expected) in cases {
        assert_eq!(truncate_keep_end(text, width), expected, "{name}");
    }
}

#[test]
fn complete_visual_prefix_stops_at_last_complete_visual_row() {
    let cases = [
        ("trailing newline", "a\n", 10, "a\n".len()),
        ("repeated trailing newline", "a\n\n", 10, "a\n\n".len()),
        ("partial row after newline", "a\nb", 10, "a\n".len()),
        ("multibyte fills row", "éa", 2, "éa".len()),
        ("multibyte partial row", "éab", 2, "éa".len()),
        ("exact width", "abc", 3, 3),
        ("one past exact width", "abcd", 3, 3),
        ("two exact rows", "abcdef", 3, 6),
        ("whitespace boundary", "hello wide", 8, "hello ".len()),
        (
            "repeated whitespace boundary",
            "hello   wide",
            8,
            "hello   ".len(),
        ),
        ("exact width trailing space", "abc ", 3, "abc".len()),
        ("fits in one row", "hello wide", 10, "hello wide".len()),
    ];
    for (case, text, width, expected) in cases {
        assert_eq!(
            complete_visual_prefix_byte_index(text, width),
            expected,
            "{case}"
        );
    }
}

// Covers: soft wrap must not put the break space at the start of the next
// line, preserves in-line whitespace, and hard-wraps tokens with no break.
// Owner: pure unit (wrap layout math)
#[test]
fn wrapped_text_prefers_whitespace_boundaries() {
    let cases = [
        ("hello wide world", 10, vec!["hello wide", "world"]),
        // Overflow lands on the break space itself.
        ("models.dev mapping.", 10, vec!["models.dev", "mapping."]),
        // Extra spaces after a width-split must not indent the continuation.
        ("hello  world", 6, vec!["hello ", "world"]),
        ("hello   wide", 8, vec!["hello   ", "wide"]),
        // A trailing wrap-boundary space is not its own continuation line.
        ("abc ", 3, vec!["abc"]),
        (
            "  indented\na  b\ntrail  ",
            20,
            vec!["  indented", "a  b", "trail  "],
        ),
        ("\tindented\n   ", 20, vec!["\tindented", "   "]),
        ("a\n\n", 10, vec!["a", ""]),
        ("你a", 1, vec!["你", "a"]),
        ("abcdefghijk", 5, vec!["abcde", "fghij", "k"]),
    ];

    for (text, width, expected) in cases {
        let mut lines = Vec::new();
        push_wrapped_text(&mut lines, text, width, Style::default(), LineFill::Natural);
        let rendered = lines.iter().map(line_text).collect::<Vec<_>>();
        assert_eq!(
            rendered,
            expected
                .iter()
                .map(|part| (*part).to_string())
                .collect::<Vec<_>>(),
            "text {text:?} width {width}"
        );
    }
}

#[test]
fn wrapped_text_keeps_list_syntax_out_of_generic_wrapping() {
    assert_eq!(
        wrap_line_at_whitespace(
            "- fixtures/downstream/no-default-features/Cargo.toml: package 0.0.0",
            39,
        ),
        vec![
            "- ",
            "fixtures/downstream/no-default-features",
            "/Cargo.toml: package 0.0.0",
        ]
    );
}

// Covers: up/down arrow must land on the character under the target column,
// including on rows past the first, where hard newlines are skipped but soft
// wraps are not.
// Owner: pure unit (composer layout math)
#[test]
fn visual_cursor_index_maps_row_and_column_to_char_index() {
    let cases = [
        // (input, width, row, column, expected char index)
        ("ab\ncdef", 80, 0, 4, 2),
        ("界a界b", 3, 0, 2, 1),
        ("abcdef", 4, 0, 2, 2),
        // Row 1 after a hard newline: the '\n' itself is not addressable.
        ("ab\ncdef", 80, 1, 2, 5),
        ("ab\ncdef", 80, 1, 9, 7),
        // Row 1 after a soft wrap: every character stays addressable.
        ("abcdef", 4, 1, 1, 5),
        ("界a界b", 3, 1, 2, 3),
        // Two hard newlines put row 2 past both of them.
        ("a\nb\ncd", 80, 2, 1, 5),
        // Word wrap: break after the space, second row starts at "world".
        ("hello world", 8, 1, 0, 6),
        ("hello world", 8, 1, 2, 8),
        // Exact-width first word: preserve mode keeps the break space on row 1.
        ("hello world", 5, 1, 0, 5),
        ("hello world", 5, 1, 1, 6),
        // Hit-testing lands at cluster boundaries, not inside selectors or joins.
        ("❤️ab", 8, 0, 1, 0),
        ("❤️ab", 8, 0, 2, 2),
        ("👨‍👩‍👧‍👦ab", 8, 0, 2, 7),
        ("👨‍👩‍👧‍👦ab", 8, 0, 3, 8),
        ("e\u{301}x", 8, 0, 1, 2),
    ];

    for (input, width, row, column, expected) in cases {
        let lines = input_visual_lines(input, width);
        assert_eq!(
            input_cursor_index_on_visual_line(input, &lines, row, column),
            expected,
            "input {input:?} width {width} row {row} column {column} lines {lines:?}"
        );
    }
}

// Covers: click/hit-test mapping uses the editable visual lines (including the
// trailing empty row after a full-width wrap) so caret placement matches paint.
// Owner: pure unit (composer layout math)
#[test]
fn input_char_index_at_position_matches_editable_layout() {
    assert_eq!(input_char_index_at_position("hello", 80, 0, 2), 2);
    assert_eq!(input_char_index_at_position("hello", 80, 0, 99), 5);
    // Soft-wrapped second row.
    assert_eq!(input_char_index_at_position("abcdefghij", 5, 1, 2), 7);
    // Full-width first visual line leaves an empty editable row for the caret.
    assert_eq!(input_char_index_at_position("abcde", 5, 1, 0), 5);
}

// Covers: caret rows/columns derive from the same visual lines that paint, so
// a wrapped composer never places the caret on a row that does not hold its
// character.
// Owner: pure unit (composer layout math)
#[test]
fn visual_caret_position_tracks_paint_rows() {
    let caret = |input: &str, cursor: usize, width: usize| {
        let lines = editable_input_visual_lines(input, width);
        visual_caret_position(&lines, input, cursor)
    };
    // Mid-token and end of input on a single row.
    assert_eq!(caret("hello", 2, 80), Position { x: 2, y: 0 });
    assert_eq!(caret("hello", 5, 80), Position { x: 5, y: 0 });
    // A cursor before a hard newline stays on its own row; after it, the next.
    assert_eq!(caret("ab\ncd", 2, 80), Position { x: 2, y: 0 });
    assert_eq!(caret("ab\ncd", 3, 80), Position { x: 0, y: 1 });
    // Soft wrap: the caret falls to the painted row of its character.
    assert_eq!(caret("hello world", 7, 8), Position { x: 1, y: 1 });
    // A full-width first row leaves an empty editable row for the caret.
    assert_eq!(caret("abcde", 5, 5), Position { x: 0, y: 1 });
    // Multibyte characters count once and place by display width.
    assert_eq!(caret("héllo", 3, 80), Position { x: 3, y: 0 });
}

// Covers: composer soft-wraps on word boundaries instead of mid-word hard cuts.
// Owner: pure unit (composer layout math)
#[test]
fn composer_input_word_wraps_at_whitespace() {
    assert_eq!(
        input_visual_lines("hello wide world", 10),
        vec!["hello wide".to_string(), " world".to_string()]
    );
    // Long tokens still hard-wrap when no break fits.
    assert_eq!(
        input_visual_lines("abcdefghijk", 5),
        vec!["abcde".to_string(), "fghij".to_string(), "k".to_string()]
    );
    // Hard newlines still split first; soft wrap applies per logical line.
    assert_eq!(
        input_visual_lines("hello world\nnext line here", 10),
        vec![
            "hello ".to_string(),
            "world".to_string(),
            "next line ".to_string(),
            "here".to_string(),
        ]
    );
}

// Covers: highlight lockstep stays aligned across preserved soft-wrap spaces.
// Owner: pure unit (composer layout math)
#[test]
fn composer_input_lines_highlight_survives_word_wrap() {
    let frame = input_frame(
        "hello world",
        /*cursor*/ 11,
        /*width*/ 8,
        Some(6..11),
    );
    let lines = frame.lines;
    let rendered = lines.iter().map(line_text).collect::<Vec<_>>();
    assert_eq!(rendered, vec!["hello ".to_string(), "world".to_string()]);
    assert_eq!(lines[1].spans.len(), 1);
    assert_eq!(lines[1].spans[0].content.as_ref(), "world");
    assert!(lines[1].spans[0]
        .style
        .add_modifier
        .contains(ratatui::style::Modifier::REVERSED));
}

// Covers: a picker must list more entries on a tall terminal instead of staying
// at the count that fits the default-height fallback.
// Owner: pure unit (picker line generation); a PTY scenario would re-assert this
// same line math through a slower path.
#[test]
fn picker_lists_more_items_on_a_taller_viewport() {
    let items = (0..40)
        .map(|index| PickerItem::new(format!("model-{index}"), format!("model-{index}")))
        .collect();
    let picker = UiPicker::models("models", items);

    let item_rows = |height: usize| {
        list_picker_frame(&picker, 80, height, /*root_escape*/ None)
            .lines
            .iter()
            // Item rows carry a selection marker before the label.
            .filter(|line| line_text(line).contains("model-"))
            .count()
    };

    assert_eq!(item_rows(13), 8);
    assert_eq!(item_rows(35), 30);
    // A viewport with no room left still shows the selected item.
    assert_eq!(item_rows(1), 1);
}

// Covers: a detail that only says its row again shows where the row is cut
// off, and nowhere else, so nothing is lost and nothing is said twice.
// Owner: pure unit (picker line generation)
#[test]
fn a_detail_that_repeats_its_row_shows_only_when_the_row_is_cut_off() {
    let values = "node0: Medium · shared: High";
    let row = |badge: &str, preview: &str| PickerItem {
        badge: Some(PickerBadge {
            text: badge.into(),
            tone: PickerBadgeTone::Warning,
        }),
        preview: Some(preview.into()),
        detail: Some(PickerDetail::Text(preview.into())),
        detail_wraps: true,
        detail_repeats_row: true,
        ..PickerItem::new("Reasoning".into(), preview.into())
    };
    // The longer badge below pushes the values of the first row further out.
    let mut rows = vec![row("Conflict", values), row("Approval required", "High")];
    align_badges(&mut rows);
    let picker = UiPicker::config("Sync node0", rows);
    for width in 40..=100 {
        let lines = list_picker_frame(&picker, width, 13, /*root_escape*/ None).lines;
        let whole = lines.iter().filter(|line| line_text(line).contains(values));
        assert_eq!(whole.count(), 1, "at {width} columns");
    }
}

// Covers: why synced settings can't change is said whole where there is room,
// and never takes the last item row or the footer off a short terminal.
// Owner: pure unit (picker line generation)
#[test]
fn a_long_scope_wraps_and_leaves_an_item_row() {
    let why = "word ".repeat(40);
    let item = PickerItem {
        detail: Some(PickerDetail::Text("The color theme.".into())),
        ..PickerItem::new("Theme".into(), "t".into())
    };
    let picker = UiPicker::config("Config", vec![item])
        .with_scope(crate::tui::picker::PickerScope::Only(why.trim().into()));
    for height in 10..=20 {
        let lines = list_picker_frame(&picker, 40, height, /*root_escape*/ None).lines;
        let text: Vec<_> = lines.iter().map(line_text).collect();
        assert!(
            lines.len() <= height,
            "{} of {height}: {text:#?}",
            lines.len()
        );
        assert!(text.iter().any(|line| line.contains("Theme")), "{text:#?}");
        // Either all of it, or a mark where it is cut off.
        let scope = text[1..].iter().take_while(|line| !line.is_empty());
        let scope = scope.cloned().collect::<String>();
        let whole = scope.matches("word").count() == 40;
        assert_eq!(whole, !scope.ends_with('…'), "{text:#?}");
        assert!(whole || height < 20, "{text:#?}");
    }
}

// Covers: a `/config` page where no row is selected counts none as selected
// and offers no Enter, which does nothing there.
// Owner: pure unit (picker line generation)
#[test]
fn a_config_page_with_nothing_selected_says_so() {
    let items = ["Bash", "Zsh"].map(|label| PickerItem::new(label.into(), label.into()));
    let mut picker = UiPicker::config("Inline shell", items.into())
        .with_config_page(crate::tui::settings_screen::ConfigPage::Root);
    let mut says = |selected: usize| {
        picker.selected = selected;
        let lines = list_picker_frame(&picker, 80, 13, /*root_escape*/ None).lines;
        let has = |text: &str| lines.iter().any(|line| line_text(line).contains(text));
        (has("(0/2)"), has("(1/2)"), has("Enter"))
    };
    assert_eq!(
        [says(0), says(2)],
        [(false, true, true), (true, false, false)]
    );
}

// Covers: wrapped key-hint rows must reduce the item viewport so the extra
// footer line is reserved instead of clipping the last bind.
// Owner: pure unit (picker line generation)
#[test]
fn picker_reserves_wrapped_footer_rows() {
    use crate::tui::PickerKeyHints;

    let items = (0..20)
        .map(|index| PickerItem::new(format!("model-{index}"), format!("model-{index}")))
        .collect();
    let picker = UiPicker::models("select model", items).with_key_hints(PickerKeyHints {
        pin_toggle: Some("Ctrl+P".into()),
        scope_toggle: Some("Ctrl+O".into()),
        tab: crate::tui::TabKey::CompleteFilter,
        ..Default::default()
    });

    let lines = list_picker_frame(&picker, 80, 13, /*root_escape*/ None).lines;
    let item_rows = lines
        .iter()
        .filter(|line| line_text(line).contains("model-"))
        .count();
    let footer: Vec<String> = lines
        .iter()
        .map(line_text)
        .filter(|text| {
            text.contains("Type to search")
                || text.contains("Enter select")
                || text.contains("Ctrl+P")
                || text.contains("Tab complete")
                || text.contains("Esc cancel")
        })
        .collect();
    assert_eq!(item_rows, 7);
    assert_eq!(
        footer.len(),
        2,
        "footer should wrap onto two rows: {footer:?}"
    );
    assert!(footer.iter().all(|line| !line.contains('…')));
}

// Covers: centering a surface must not add layout spaces to copied text.
// Owner: transcript layout and selection, before terminal painting.
#[test]
fn surface_gutter_centers_without_indenting_copied_text() {
    use rho_tui_parts::{SelectionPosition, TextSelection};

    let mut selection = TextSelection::with_leading_gutter(
        SelectionPosition { line: 0, column: 0 },
        TRANSCRIPT_LEADING_GUTTER,
    );
    selection.update(SelectionPosition {
        line: 1,
        column: 100,
    });
    for (available, left) in [(60, 1), (80, 1), (81, 1), (83, 2), (120, 21)] {
        let gutter = crate::tui::surface::leading_gutter(available);
        let lines =
            ["Deploy", "  staging"].map(|text| pad_line_with_gutter(Line::raw(text), gutter));
        assert_eq!(line_text(&lines[0]).find('D'), Some(left));
        assert_eq!(
            selection.selected_text(&lines, 0),
            Some("Deploy\n  staging".into())
        );
    }
}

// Covers: side gutters must not extend link underlines past the URL text, and
// keep the body background band (user messages).
// Owner: pure TUI layout policy.
#[test]
fn pad_display_line_strips_underline_from_edge_spaces() {
    let link = Theme::markdown_link();
    let padded = pad_display_line(Line::from(Span::styled("https://example.com", link)));

    assert_eq!(
        padded
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>(),
        [" ", "https://example.com", " "]
    );
    assert_eq!(
        padded.spans[0].style,
        chrome_edge_style(link),
        "leading gutter keeps colors without underline"
    );
    assert_eq!(padded.spans[1].style, link, "link body keeps underline");
    assert_eq!(
        padded.spans[2].style,
        chrome_edge_style(link),
        "trailing gutter keeps colors without underline"
    );
    assert!(!padded.spans[0]
        .style
        .add_modifier
        .contains(Modifier::UNDERLINED));
    assert!(!padded.spans[2]
        .style
        .add_modifier
        .contains(Modifier::UNDERLINED));

    let style = Theme::user_message();
    let padded = pad_display_line(Line::from(Span::styled("hi", style)));
    assert_eq!(padded.spans[0].style.bg, style.bg);
    assert_eq!(padded.spans[2].style.bg, style.bg);
}

// Covers: Entry::Error must stay distinguishable from Notice without color.
// Owner: pure TUI render policy.
#[test]
fn error_entries_include_text_severity_marker() {
    struct RestoreTheme(String);
    impl Drop for RestoreTheme {
        fn drop(&mut self) {
            Theme::apply_committed(&self.0);
        }
    }

    let _restore_theme = RestoreTheme(Theme::committed_id());
    Theme::apply_committed("monochrome-dark");

    let message = "could not save theme";
    let error_lines = entry_lines(
        &crate::tui::Entry::Error(message.into()),
        40,
        /*max_tool_output_lines*/ 0,
        /*max_image_height*/ 0,
    );
    let notice_lines = entry_lines(
        &crate::tui::Entry::Notice(message.into()),
        40,
        /*max_tool_output_lines*/ 0,
        /*max_image_height*/ 0,
    );

    let error_text = line_text(&error_lines[0]);
    let notice_text = line_text(&notice_lines[0]);
    assert_eq!(
        error_text.trim(),
        format!("error: {message}"),
        "errors keep a stable text marker under monochrome"
    );
    assert_eq!(notice_text.trim(), message, "notices stay unmarked");
    assert_ne!(
        error_text.trim(),
        notice_text.trim(),
        "same body text must not collide once color is gone"
    );
}

// Covers: duration receipts stay off the last markdown body row.
// Owner: entry render layout.
#[test]
fn duration_receipt_leaves_a_blank_row_after_body() {
    let receipt =
        crate::tui::turn_end::TurnReceipt::token_limit(std::time::Duration::from_millis(2_300));
    let body_only = crate::tui::Entry::Assistant("Hello".into());
    let with_receipt = crate::tui::Entry::Assistant(crate::tui::AssistantEntry {
        text: "Hello".into(),
        receipt: Some(receipt),
    });
    let summary_only =
        crate::tui::Entry::Assistant(crate::tui::AssistantEntry::receipt_only(receipt));

    let without = entry_lines(
        &body_only, 40, /*max_tool_output_lines*/ 0, /*max_image_height*/ 0,
    );
    let with = entry_lines(
        &with_receipt,
        40,
        /*max_tool_output_lines*/ 0,
        /*max_image_height*/ 0,
    );
    let summary = entry_lines(
        &summary_only,
        40,
        /*max_tool_output_lines*/ 0,
        /*max_image_height*/ 0,
    );
    let without_text: Vec<String> = without.iter().map(line_text).collect();
    let with_text: Vec<String> = with.iter().map(line_text).collect();
    let summary_text: Vec<String> = summary.iter().map(line_text).collect();
    let body_end = without_text.len() - 1;

    assert_eq!(
        &with_text[..body_end],
        &without_text[..body_end],
        "receipt should leave the body prefix unchanged: {with_text:?}"
    );
    assert!(
        with_text[body_end].trim().is_empty(),
        "body and receipt need a blank between them: {with_text:?}"
    );
    assert!(
        !with_text[body_end + 1].trim().is_empty(),
        "receipt should sit above the trailing spacer: {with_text:?}"
    );
    assert_eq!(
        with_text.last(),
        without_text.last(),
        "receipt should keep the trailing spacer: {with_text:?}"
    );
    assert!(
        !summary_text
            .first()
            .is_some_and(|line| line.trim().is_empty()),
        "summary-only entries should not lead with a blank: {summary_text:?}"
    );
}
