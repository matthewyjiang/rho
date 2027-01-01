use pretty_assertions::assert_eq;

use super::{PickerAction, PickerItem, UiPicker};

fn item(label: &str) -> PickerItem {
    PickerItem::new(label.into(), label.into())
}

// Covers: invalid regex filters must not look like ordinary empty matches.
// Owner: tui picker matching
#[test]
fn empty_match_message_distinguishes_invalid_regex() {
    let mut picker = UiPicker::new(
        "list",
        vec![item("alpha"), item("beta")],
        PickerAction::Workflow,
    );

    picker.filter = "nope".into();
    assert_eq!(picker.matching_indices(), Vec::<usize>::new());
    assert!(!picker.filter_is_invalid_regex());
    assert_eq!(picker.empty_match_message(), "no matches");

    picker.filter = "(".into();
    assert_eq!(picker.matching_indices(), Vec::<usize>::new());
    assert!(picker.filter_is_invalid_regex());
    assert_eq!(picker.empty_match_message(), "invalid regex");
}

// Covers: Tab must not fill the filter from a row that opts out of completion.
// Owner: tui picker filter completion
#[test]
fn complete_filter_skips_rows_that_opt_out() {
    let mut picker = UiPicker::new(
        "select model for explorer",
        vec![
            PickerItem {
                allow_filter_completion: false,
                ..PickerItem::new("Use conversation model".into(), "use-conversation".into())
            },
            item("openai/gpt-5.5"),
        ],
        PickerAction::SelectInternalAgentModel,
    );
    picker.selected = 0;
    picker.filter = "gpt".into();
    picker.complete_filter();
    assert_eq!(picker.filter, "gpt");

    picker.selected = 1;
    picker.complete_filter();
    assert_eq!(picker.filter, "openai/gpt-5.5");
}

// Covers: fuzzy pickers must find items by any visible short field, not only
// the internal value; a user typing a label or badge word must get a match.
// Owner: tui picker filter policy
#[test]
fn fuzzy_filter_matches_label_section_and_badge() {
    let mut labeled = item("anthropic/claude-fable-5");
    labeled.value = "claude-fable-5".into();
    let mut sectioned = item("gpt-oss:120b");
    sectioned.section = Some("OLLAMA CLOUD".into());
    let mut badged = item("kimi-k3");
    badged.badge = Some(super::PickerBadge {
        text: "pinned".into(),
        tone: super::PickerBadgeTone::Favorite,
    });
    let items = vec![labeled, sectioned, badged];

    let matches_for = |filter: &str| super::fuzzy_picker_matching_indices(&items, filter);
    assert_eq!(matches_for("anthropic"), vec![0], "label word must match");
    assert_eq!(matches_for("ollama"), vec![1], "section word must match");
    assert_eq!(matches_for("pinned"), vec![2], "badge word must match");
    assert_eq!(matches_for("zzzz"), Vec::<usize>::new());
}

// Covers: no filter mode matches a row's value, which nobody sees, while each
// matches the search terms a row declares and completes to text that matches.
// Owner: tui picker filter policy
#[test]
fn filters_match_declared_terms_and_never_the_value() {
    let row = PickerItem {
        search_terms: vec!["nested".into()],
        ..PickerItem::new("Models".into(), "config:agent".into())
    };
    for action in [
        PickerAction::Config,
        PickerAction::SelectModel,
        PickerAction::RecallPrompt,
    ] {
        let mut picker = UiPicker::new("list", vec![row.clone()], action.clone());
        let mut finds = |filter: &str| {
            picker.filter = filter.into();
            !picker.matching_indices().is_empty()
        };
        let found = ["agent", "nested", "models"].map(&mut finds);
        picker.complete_filter();
        assert_eq!(
            (found, picker.matching_indices().len()),
            ([false, true, true], 1),
            "{action:?}"
        );
    }
}

// Covers: typing a row's own text must match that row. The bonus-seeking walk
// is greedy and can strand the rest of the needle on a haystack that repeats
// characters, which read to the user as "no matches" for the exact label.
// Owner: tui picker filter policy
#[test]
fn fuzzy_filter_matches_a_row_by_its_full_text() {
    let items = vec![
        item("claude-code/default"),
        item("claude-code/opus"),
        item("anthropic/claude-fable-5"),
    ];

    let matches_for = |filter: &str| super::fuzzy_picker_matching_indices(&items, filter);
    assert_eq!(matches_for("claude-code/opus"), vec![1]);
    assert_eq!(matches_for("claude-code/default"), vec![0]);
    assert_eq!(matches_for("opus"), vec![1]);
    assert_eq!(matches_for("claude-code"), vec![0, 1]);
}

// Covers: prompt search treats typed text literally (no regex errors on code),
// ignores case, keeps recency order, and never matches across row fields.
// Owner: tui picker filter policy
#[test]
fn literal_filter_matches_typed_text_in_row_order() {
    let rows = ["ship it", "fix vec.push(x)", "Ship the docs"];
    let cases = [
        ("code", "vec.push(", vec!["fix vec.push(x)"]),
        ("case and order", "SHIP", vec!["ship it", "Ship the docs"]),
        ("no match across fields", "it ship", vec![]),
    ];
    for (case, filter, expected) in cases {
        let mut picker = UiPicker::new(
            "Prompt history",
            rows.into_iter().map(item).collect(),
            PickerAction::RecallPrompt,
        );
        picker.filter = filter.into();
        let matched = picker
            .matching_indices()
            .iter()
            .map(|&index| picker.items[index].label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(matched, expected, "{case}");
        assert!(!picker.filter_is_invalid_regex(), "{case}");
    }
}

// Covers: the wheel and absolute scrollbar jumps scroll the nav viewport
// without moving the selection, clamp to the overflow range, and keyboard
// navigation afterwards brings the window back to the selection with minimal
// movement.
// Owner: tui picker nav scroll policy
#[test]
fn nav_wheel_scroll_is_independent_of_selection() {
    let items = (0..20).map(|i| item(&format!("item-{i:02}"))).collect();
    let mut picker = UiPicker::new("list", items, PickerAction::ViewAgent);
    let viewport = 5;
    assert_eq!(picker.nav_window_start(viewport), 0);

    picker.scroll_nav_by(6, viewport);
    assert_eq!(picker.nav_window_start(viewport), 6);
    assert_eq!(picker.selected, 0, "wheel must not move the selection");

    picker.scroll_nav_by(100, viewport);
    assert_eq!(picker.nav_window_start(viewport), 15, "clamps to max start");

    picker.scroll_nav_to(9, viewport);
    assert_eq!(picker.nav_window_start(viewport), 9);
    picker.scroll_nav_to(100, viewport);
    assert_eq!(picker.nav_window_start(viewport), 15);
    assert_eq!(picker.selected, 0, "jumps keep the selection");

    picker.select_next();
    assert_eq!(picker.selected, 1);
    assert_eq!(
        picker.nav_window_start(viewport),
        1,
        "keyboard navigation snaps the window back to the selection"
    );
}

// Covers: a click goes to the row last painted, not a newer window that
// hasn't reached the screen. Headers are not items and clicking pins the view.
// Owner: picker geometry; the PTY cannot interleave a click before repaint.
#[test]
fn click_selects_the_painted_row_and_keeps_its_window() {
    use super::{input::apply_overlay_pointer, overlay::render_picker_overlay, PickerMouseEvent};
    let items = (0..60)
        .map(|i| {
            let mut it = item(&format!("row-{i}"));
            it.section = Some("GROUP".into());
            it
        })
        .collect();
    let mut picker = UiPicker::new("list", items, PickerAction::ViewAgent);
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let hits = render_picker_overlay(&picker, area).hits;
    let nav = hits.layout.nav_body_rect();
    let click = PickerMouseEvent::Click(std::time::Instant::now());
    assert_eq!(
        apply_overlay_pointer(&mut picker, &hits, click, nav.x, nav.y),
        None
    );

    let viewport = hits.layout.nav_viewport_rows();
    picker.scroll_nav_by(3, viewport);
    let hits = render_picker_overlay(&picker, area).hits;
    picker.scroll_nav_by(1, viewport);
    assert_eq!(
        apply_overlay_pointer(&mut picker, &hits, click, nav.x, nav.y + 1),
        Some(3)
    );
    assert_eq!(picker.nav_window_start(viewport), 3);
}

// Covers: one wheel step down from no selection is the first row.
// Owner: pure unit (picker selection)
#[test]
fn a_step_down_from_no_selection_is_the_first_row() {
    let items = vec![item("alpha"), item("beta")];
    let mut picker = UiPicker::new("list", items, PickerAction::Config);
    picker.selected = picker.items.len();
    picker.select_by_offset(1);
    assert_eq!(picker.selected_index(), Some(0));
}

// Covers: after deleting a nearby row the reopened picker must land on the
// following match, not jump back to the top of the list.
// Owner: pure unit (picker cursor restore)
#[test]
fn restore_cursor_keeps_nearby_match_after_removal() {
    let items = (0..10)
        .map(|i| item(&format!("row-{i:02}")))
        .collect::<Vec<_>>();
    let mut picker = UiPicker::new("list", items, PickerAction::Workflow);
    picker.select_by_offset(6);
    assert_eq!(picker.selected_item().unwrap().value, "row-06");
    let cursor = picker.cursor();
    assert_eq!(cursor.match_index, 6);

    let remaining = (0..10)
        .filter(|i| *i != 6)
        .map(|i| item(&format!("row-{i:02}")))
        .collect::<Vec<_>>();
    let mut reopened = UiPicker::new("list", remaining, PickerAction::Workflow);
    reopened.restore_cursor(&cursor);
    assert_eq!(
        reopened.selected_item().unwrap().value,
        "row-07",
        "cursor should advance to the next surviving neighbor"
    );
}

// Covers: the wrapped-detail cache keys on detail content, so replacing an
// item's detail in place never serves the previous item's rows.
// Owner: picker detail layout
#[test]
fn detail_cache_refreshes_when_detail_changes_in_place() {
    let mut first = item("alpha");
    first.detail = Some("before".into());
    let mut picker = UiPicker::new("list", vec![first], PickerAction::ViewAgent);
    let text = |picker: &UiPicker| {
        picker.wrapped_detail_lines(40)[0]
            .spans
            .iter()
            .map(|span| span.content.to_string())
            .collect::<String>()
    };
    assert_eq!(text(&picker), "before");

    // Same length, same slot: the old length+pointer key would miss this.
    picker.items[0].detail = Some("after!".into());
    assert_eq!(text(&picker), "after!");
}
