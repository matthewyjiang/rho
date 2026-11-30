use pretty_assertions::assert_eq;

use super::*;
use crate::tui::{
    feed_image::FeedImage,
    render::entry_lines,
    syntax::{reset_highlight_line_calls, take_highlight_line_calls, warm_syntax_set},
};

fn no_images(_: usize, _: &[MarkdownImageSource]) -> Vec<(usize, FeedImage)> {
    Vec::new()
}

fn settings(width: usize) -> HistoryRenderSettings {
    HistoryRenderSettings {
        width,
        max_tool_output_lines: 10,
        zen_mode: false,
        show_reasoning_output: true,
        theme_generation: 0,
        max_image_height: crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
        path_icons: false,
    }
}

fn settings_with(
    width: usize,
    max_tool_output_lines: usize,
    zen_mode: bool,
) -> HistoryRenderSettings {
    HistoryRenderSettings {
        width,
        max_tool_output_lines,
        zen_mode,
        show_reasoning_output: true,
        theme_generation: 0,
        max_image_height: crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
        path_icons: false,
    }
}

#[test]
fn caches_unicode_wrapped_lines_and_code_copy_target_without_rendering_drift() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    let mut cache = HistoryLineCache::default();
    let entries = vec![Entry::Assistant("你好你好你好\n```text\nλ🙂\n```".into())];
    let expected_lines = entry_lines(
        &entries[0],
        12,
        10,
        crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
    );

    let mut cached_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(12),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    let blocks = cache.code_blocks(&entries, settings(12), &no_images);

    assert_eq!(cached_lines, expected_lines);
    assert_eq!(
        blocks,
        &[CachedCodeBlock {
            line: 2,
            copy_columns: 4..10,
            text: Arc::from("λ🙂"),
        }]
    );
}

#[test]
fn incrementally_extends_assistant_markdown_without_rendering_drift() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    let mut cache = HistoryLineCache::default();
    let mut entries = vec![Entry::Assistant("intro\n\nheader | value\n".into())];
    let mut cached_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("--- | ---\nrow | `one`\n");
    cache.entry_appended(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            32,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("\n## streamed heading\n");
    cache.entry_appended(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            32,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("\n```rust\nlet answer = 42;\n");
    cache.entry_appended(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            32,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("println!(\"{answer}\");\n```\ndone\n");
    cache.entry_appended(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );

    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            32,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
    assert_eq!(
        cache.code_blocks(&entries, settings(32), &no_images).len(),
        1
    );
    assert!(cache.entries[0]
        .incremental
        .as_ref()
        .is_some_and(|cached| cached.stable_source_len > "intro\n\n".len()));
}

// Covers: streamed reasoning extends the cached entry without re-render drift;
// closing the thought falls back to a full re-render for the summary suffix.
// Owner: history line cache (incremental append)
#[test]
fn incrementally_extends_reasoning_text_without_rendering_drift() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    let full_slice = HistoryLineSlice {
        start: 0,
        count: usize::MAX,
    };
    let mut cache = HistoryLineCache::default();
    let mut entries = vec![Entry::Reasoning(crate::tui::ReasoningEntry::new(
        "weighing the first option\n",
    ))];
    let mut cached_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        full_slice,
        &mut cached_lines,
        &no_images,
    );

    let Entry::Reasoning(reasoning) = &mut entries[0] else {
        unreachable!();
    };
    reasoning
        .text
        .push_str("against a `second` option\n\n## verdict\nkeep it simple\n");
    cache.entry_appended(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        full_slice,
        &mut cached_lines,
        &no_images,
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            32,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
    assert!(cache.entries[0]
        .incremental
        .as_ref()
        .is_some_and(|cached| { cached.stable_source_len > "weighing the first option\n".len() }));

    // Closing the thought appends the summary line, which the incremental path
    // cannot produce; the entry re-renders whole and must still match.
    let Entry::Reasoning(reasoning) = &mut entries[0] else {
        unreachable!();
    };
    reasoning.thought_for = Some(std::time::Duration::from_secs(3));
    cache.invalidate_from(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(32),
        full_slice,
        &mut cached_lines,
        &no_images,
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            32,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
}

// Covers: a growing rust fence must not re-highlight already committed body
// Owner: history line cache (incremental append)
#[test]
fn incrementally_extends_open_fence_without_rehighlighting_committed_lines() {
    warm_syntax_set();
    let mut cache = HistoryLineCache::default();
    let mut body = String::from("```rust\n");
    for index in 0..40 {
        body.push_str(&format!("    let value_{index} = {index};\n"));
    }
    let mut entries = vec![Entry::Assistant(body.into())];
    let mut cached_lines = Vec::new();
    reset_highlight_line_calls();
    cache.extend_visible_lines(
        &entries,
        settings(80),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    let first_highlights = take_highlight_line_calls();
    assert!(first_highlights >= 40, "{first_highlights}");

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("    let extra = 1;\n    let more = 2;\n");
    cache.entry_appended(0);
    cached_lines.clear();
    reset_highlight_line_calls();
    cache.extend_visible_lines(
        &entries,
        settings(80),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    let second_highlights = take_highlight_line_calls();
    assert!(
        second_highlights < first_highlights / 2,
        "second={second_highlights} first={first_highlights}"
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            80,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
}

fn paint_cached(
    cache: &mut HistoryLineCache,
    entries: &[Entry],
    settings: HistoryRenderSettings,
) -> Vec<ratatui::text::Line<'static>> {
    let mut lines = Vec::new();
    cache.extend_visible_lines(
        entries,
        settings,
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut lines,
        &no_images,
    );
    lines
}

fn expected_entry_lines(entry: &Entry, width: usize) -> Vec<ratatui::text::Line<'static>> {
    entry_lines(
        entry,
        width,
        10,
        crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
    )
}

// Covers: one incremental append must paint exactly what a full render does:
// prose after a closed fence or a table stays visible, new table rows paint
// against frozen widths, and a later wider cell reflows the table.
// Owner: history line cache (incremental append)
#[test]
fn incremental_appends_match_a_full_render() {
    let table = "| Name | Value |\n| --- | --- |\n| rho | 1 |\n";
    let cases = [
        (
            "prose after a closed fence",
            "```rust\nlet value = 1;\n",
            "```\nThe function",
        ),
        ("new table rows", table, "| agent | 2 |\n"),
        (
            "later wider cell",
            "| A | B |\n| --- | --- |\n| x | y |\n",
            "| much-longer-cell | z |\n",
        ),
        ("prose after a table", table, "After the table"),
    ];
    for (name, initial, appended) in cases {
        let mut cache = HistoryLineCache::default();
        let mut entries = vec![Entry::Assistant(initial.into())];
        assert_eq!(
            paint_cached(&mut cache, &entries, settings(40)),
            expected_entry_lines(&entries[0], 40),
            "{name}: initial paint"
        );

        let Entry::Assistant(text) = &mut entries[0] else {
            unreachable!();
        };
        text.push_str(appended);
        cache.entry_appended(0);
        assert_eq!(
            paint_cached(&mut cache, &entries, settings(40)),
            expected_entry_lines(&entries[0], 40),
            "{name}: after append"
        );
    }
}

/// The links on every row once each queued path check has run.
fn checked_links(cache: &mut HistoryLineCache, entries: &[Entry]) -> Vec<RowLink> {
    let all = HistoryLineSlice {
        start: 0,
        count: usize::MAX,
    };
    cache.visible_links(entries, settings(40), all, &no_images);
    while let Some(check) = cache.take_path_check() {
        cache.apply_path_check(check.run());
        cache.visible_links(entries, settings(40), all, &no_images);
    }
    cache.visible_links(entries, settings(40), all, &no_images)
}

// Covers: appending to an entry whose rows carry path links must not keep
// links over rows the append replaced, nor miss paths in the new text.
// Owner: history line cache (incremental append)
#[test]
fn appends_to_a_linked_entry_link_like_a_fresh_render() {
    let workspace = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(workspace.path().join("src")).expect("mkdir");
    std::fs::write(workspace.path().join("src/a.rs"), "").expect("write");
    let fresh_cache = || {
        let mut cache = HistoryLineCache::default();
        cache.set_path_workspace(workspace.path());
        cache
    };
    let mut entries = vec![Entry::Assistant("Read src/a.rs first.\n\n".into())];
    let mut cache = fresh_cache();
    assert_eq!(checked_links(&mut cache, &entries).len(), 1);

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("Then\n\nedit src/a.rs again.\n\n");
    cache.entry_appended(0);
    let appended = checked_links(&mut cache, &entries);
    assert_eq!(appended, checked_links(&mut fresh_cache(), &entries));
    assert_eq!(appended.len(), 2);
}

// Covers: turning `icons` on or off mid-session redraws cached rows, so a
// linked path gains or loses its icon and its link moves with it.
// Owner: history line cache (settings invalidation)
#[test]
fn toggling_path_icons_redraws_cached_rows() {
    let workspace = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(workspace.path().join("src")).expect("mkdir");
    std::fs::write(workspace.path().join("src/a.rs"), "").expect("write");
    let mut cache = HistoryLineCache::default();
    cache.set_path_workspace(workspace.path());
    let entries = vec![Entry::Assistant("Read src/a.rs first.".into())];
    checked_links(&mut cache, &entries);

    let all = HistoryLineSlice {
        start: 0,
        count: usize::MAX,
    };
    let mut painted = |path_icons| {
        let settings = HistoryRenderSettings {
            path_icons,
            ..settings(40)
        };
        let mut lines = Vec::new();
        cache.extend_visible_lines(&entries, settings, all, &mut lines, &no_images);
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .filter(|row: &String| row.contains("src/a.rs"))
            .collect();
        let columns: Vec<_> = cache
            .visible_links(&entries, settings, all, &no_images)
            .into_iter()
            .map(|link| link.columns)
            .collect();
        (text, columns)
    };
    let (plain_rows, plain_columns) = painted(false);
    let (icon_rows, icon_columns) = painted(true);
    assert_eq!(
        icon_rows,
        plain_rows
            .iter()
            .map(|row| row.replace("src/a.rs", "\u{e7a8}\u{a0}src/a.rs"))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        icon_columns,
        plain_columns
            .iter()
            .map(|columns| columns.start + 2..columns.end + 2)
            .collect::<Vec<_>>()
    );
    assert_eq!(painted(false), (plain_rows, plain_columns));
}

#[path = "history_cache_copy_tests.rs"]
mod copy;

#[path = "history_cache_reasoning_tests.rs"]
mod reasoning;

#[test]
fn streams_mermaid_then_caches_the_closed_diagram_by_width() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    let mut cache = HistoryLineCache::default();
    let mut entries = vec![Entry::Assistant(
        "```mermaid\nflowchart LR\nA[Parse] --> B[Render]\n".into(),
    )];
    let mut cached_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(80),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );
    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            80,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("```");
    cache.entry_appended(0);
    cached_lines.clear();
    cache.extend_visible_lines(
        &entries,
        settings(80),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut cached_lines,
        &no_images,
    );

    assert_eq!(
        cached_lines,
        entry_lines(
            &entries[0],
            80,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
    assert_eq!(
        cache.code_blocks(&entries, settings(80), &no_images)[0]
            .text
            .as_ref(),
        "flowchart LR\nA[Parse] --> B[Render]"
    );

    let mut narrow_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(36),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut narrow_lines,
        &no_images,
    );
    assert_eq!(
        narrow_lines,
        entry_lines(
            &entries[0],
            36,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
    assert_ne!(cached_lines, narrow_lines);
}

// Covers: mermaid tails relayout from the header so cache matches markdown,
// including a malformed last line that walks back to last-good art.
// Owner: history line cache (incremental append)
#[test]
fn incrementally_repaints_open_mermaid_from_the_header() {
    let mut cache = HistoryLineCache::default();
    let mut entries = vec![Entry::Assistant("```mermaid\nflowchart LR\n".into())];
    let _ = paint_cached(&mut cache, &entries, settings(80));

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("A[Parse] --> B[Render]\n");
    cache.entry_appended(0);
    assert_eq!(
        paint_cached(&mut cache, &entries, settings(80)),
        expected_entry_lines(&entries[0], 80)
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("A -->\n");
    cache.entry_appended(0);
    assert_eq!(
        paint_cached(&mut cache, &entries, settings(80)),
        expected_entry_lines(&entries[0], 80)
    );
}

// Covers: mermaid incomplete tokens skip a live re-parse but still refresh COPY.
// Owner: history line cache (incremental append)
#[test]
fn mermaid_incomplete_append_refreshes_copy_without_rerender() {
    let mut cache = HistoryLineCache::default();
    let mut entries = vec![Entry::Assistant(
        "```mermaid\nflowchart LR\nA[Parse] --> B[Render]\n".into(),
    )];
    let before = paint_cached(&mut cache, &entries, settings(80));
    assert_eq!(
        cache.code_blocks(&entries, settings(80), &no_images)[0]
            .text
            .as_ref(),
        "flowchart LR\nA[Parse] --> B[Render]"
    );

    let Entry::Assistant(text) = &mut entries[0] else {
        unreachable!();
    };
    text.push_str("C[Copy]");
    cache.entry_appended(0);
    assert_eq!(paint_cached(&mut cache, &entries, settings(80)), before);
    assert_eq!(
        cache.code_blocks(&entries, settings(80), &no_images)[0]
            .text
            .as_ref(),
        "flowchart LR\nA[Parse] --> B[Render]\nC[Copy]"
    );
}

#[test]
fn resizing_keeps_mermaid_code_block_source_stable() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    let source = crate::tui::markdown::PHASE_CHAIN_FLOWCHART;
    let entries = vec![Entry::Assistant(
        format!("```mermaid\n{source}\n```").into(),
    )];
    let mut cache = HistoryLineCache::default();

    let mut wide = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(100),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut wide,
        &no_images,
    );
    let mut narrow = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(40),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut narrow,
        &no_images,
    );

    assert_ne!(wide, narrow);
    assert_eq!(
        wide,
        entry_lines(
            &entries[0],
            100,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
    assert_eq!(
        narrow,
        entry_lines(
            &entries[0],
            40,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
    for width in [100, 40] {
        assert_eq!(
            cache.code_blocks(&entries, settings(width), &no_images)[0]
                .text
                .as_ref(),
            source
        );
    }
}

#[test]
fn invalidating_an_assistant_entry_refreshes_code_block_contents() {
    let mut cache = HistoryLineCache::default();
    let mut entries = vec![Entry::Assistant("```\nfirst\n```".into())];
    assert_eq!(
        cache.code_blocks(&entries, settings(30), &no_images)[0]
            .text
            .as_ref(),
        "first"
    );

    entries[0] = Entry::Assistant("```\nsecond\n```".into());
    cache.invalidate_from(0);

    assert_eq!(
        cache.code_blocks(&entries, settings(30), &no_images)[0]
            .text
            .as_ref(),
        "second"
    );
}

#[test]
fn open_stream_tail_omits_trailing_blank_until_closed() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    use crate::tui::render::{render_entry_with_options, TrailingBlank};

    let mut cache = HistoryLineCache::default();
    let entries = vec![Entry::Assistant("Hello committed line\n".into())];

    cache.set_open_stream_tail(true);
    let open_count = cache.line_count(&entries, settings(60), &no_images);
    let mut open_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(60),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut open_lines,
        &no_images,
    );
    assert_eq!(open_lines.len(), open_count);
    assert_eq!(
        open_lines,
        render_entry_with_options(
            &entries[0],
            60,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT,
            TrailingBlank::Omit,
            &mut crate::tui::path_links::PathLinker::off(),
        )
        .lines
    );

    cache.set_open_stream_tail(false);
    let closed_count = cache.line_count(&entries, settings(60), &no_images);
    assert_eq!(closed_count, open_count + 1);
    let mut closed_lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(60),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut closed_lines,
        &no_images,
    );
    assert_eq!(
        closed_lines,
        entry_lines(
            &entries[0],
            60,
            10,
            crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT
        )
    );
}

// Covers: an entry appended while the stream tail is still open must not strand
// the previous tail without its trailing blank. CI load can paint the cache
// after a tool card lands but before the tail flag clears, which dropped the
// gap above the card.
// Owner: history line cache spacing.
#[test]
fn entry_appended_under_open_tail_restores_previous_tail_blank() {
    use crate::tui::ToolEntry;

    let mut entries = vec![Entry::Assistant("I'll inspect the middleware.\n".into())];
    let mut cache = HistoryLineCache::default();
    cache.set_open_stream_tail(true);
    let _ = cache.line_count(&entries, settings(60), &no_images);

    entries.push(Entry::Tool(ToolEntry::new(
        rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Ok,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("read_file(a.rs)", None),
        ),
        false,
        None,
        None,
    )));
    let _ = cache.line_count(&entries, settings(60), &no_images);
    cache.set_open_stream_tail(false);

    let mut lines = Vec::new();
    cache.extend_visible_lines(
        &entries,
        settings(60),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut lines,
        &no_images,
    );
    let mut fresh_lines = Vec::new();
    HistoryLineCache::default().extend_visible_lines(
        &entries,
        settings(60),
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut fresh_lines,
        &no_images,
    );
    assert_eq!(lines, fresh_lines);
}

fn zen_test_tool() -> Entry {
    Entry::Tool(crate::tui::ToolEntry::new(
        rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Running,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("read_file(a.rs)", None),
        ),
        false,
        None,
        None,
    ))
}

// Covers: zen mode folds tool/reasoning lines into one run summary while keeping
// entry indices stable.
// Owner: history line cache display policy.
#[test]
fn zen_mode_collapses_tool_and_reasoning_lines_and_restores_them() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    use crate::tui::ReasoningEntry;

    let entries = vec![
        Entry::User("hi".into()),
        zen_test_tool(),
        Entry::Reasoning(ReasoningEntry::new("secret plan")),
        Entry::Assistant("hello".into()),
    ];

    let mut cache = HistoryLineCache::default();
    let full = cache.line_count(&entries, settings(40), &no_images);
    assert!(full > 2);

    let zen = paint_cached(&mut cache, &entries, settings_with(40, 10, true));
    let image_height = crate::tui::feed_image::DEFAULT_IMAGE_HEIGHT;
    let expected = [
        entries[0].clone(),
        crate::tui::zen_tool_run::summary_entry(1),
        entries[3].clone(),
    ]
    .iter()
    .flat_map(|entry| entry_lines(entry, 40, 10, image_height))
    .collect::<Vec<_>>();
    assert_eq!(zen, expected);

    // Toggling zen off rebuilds the suppressed entries.
    let restored = cache.line_count(&entries, settings(40), &no_images);
    assert_eq!(restored, full);
}

// Covers: a warm zen cache refreshes the run summary count when later tools
// append to or drop from the run, matching a cold render.
// Owner: history line cache display policy.
#[test]
fn zen_run_summary_tracks_appended_and_removed_tools() {
    use crate::tui::ReasoningEntry;

    let zen = settings_with(40, 10, true);
    let mut entries = vec![Entry::Assistant("before".into()), zen_test_tool()];
    let mut cache = HistoryLineCache::default();
    paint_cached(&mut cache, &entries, zen);

    let steps: [fn(&mut Vec<Entry>); 3] = [
        |entries| entries.push(Entry::Reasoning(ReasoningEntry::new("more"))),
        |entries| entries.push(zen_test_tool()),
        |entries| {
            entries.truncate(2);
        },
    ];
    for step in steps {
        step(&mut entries);
        let warm = paint_cached(&mut cache, &entries, zen);
        let cold = paint_cached(&mut HistoryLineCache::default(), &entries, zen);
        assert_eq!(warm, cold);
    }
}

// Covers: tool expand/collapse resplices only the toggled card; later assistant
// markdown is not re-rendered (line identity of the suffix is preserved).
// Owner: history line cache surgical update
#[test]
fn resplice_tool_expand_preserves_later_assistant_lines() {
    // Rendered lines are compared across separate render passes; hold the lock
    // so theme-switching tests cannot restyle the second pass mid-test.
    use crate::tui::ToolEntry;
    use rho_protocol::display::{
        DiffRow, DiffRowKind, ToolBody, ToolCard, ToolCardStatus, ToolFamily, ToolHeader,
    };

    // Long body so collapsed vs expanded heights differ under max_tool_output_lines=2.
    let rows: Vec<_> = (0..20)
        .map(|i| DiffRow::new(DiffRowKind::Added, Some(i + 1), format!("line_{i}")))
        .collect();
    let card = ToolCard::new(
        ToolCardStatus::Ok,
        ToolFamily::FileDiff,
        ToolHeader::call("str_replace", Some("f.rs".into())),
    )
    .with_body(ToolBody::Diff(rows));

    let mut entries = vec![
        Entry::User("go".into()),
        Entry::Tool(ToolEntry::new(card, false, None, None)),
        Entry::Assistant(("# big\n\n".to_string() + &"paragraph\n\n".repeat(30)).into()),
    ];

    let mut cache = HistoryLineCache::default();
    let width = 40usize;
    let max_lines = 2usize;
    let s = settings_with(width, max_lines, false);

    let mut before = Vec::new();
    cache.extend_visible_lines(
        &entries,
        s,
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut before,
        &no_images,
    );
    let assistant_range = cache.entry_ranges[2].clone();
    let assistant_before = before[assistant_range.clone()].to_vec();
    let total_before = before.len();

    // Expand the tool surgically.
    if let Entry::Tool(tool) = &mut entries[1] {
        tool.expanded = true;
    }
    cache.resplice_entries([1]);
    let mut after = Vec::new();
    cache.extend_visible_lines(
        &entries,
        s,
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut after,
        &no_images,
    );

    let assistant_range_after = cache.entry_ranges[2].clone();
    assert!(
        after.len() > total_before,
        "expanded tool should grow the transcript"
    );
    assert_eq!(
        &after[assistant_range_after.clone()],
        &assistant_before[..],
        "assistant suffix lines must be preserved by content"
    );
    // Range must have shifted by the tool height delta.
    let delta = after.len() as isize - total_before as isize;
    assert_eq!(
        assistant_range_after.start as isize,
        assistant_range.start as isize + delta
    );

    // Full rebuild must match surgical result (correctness oracle).
    cache.invalidate_from(0);
    let mut rebuilt = Vec::new();
    cache.extend_visible_lines(
        &entries,
        s,
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut rebuilt,
        &no_images,
    );
    assert_eq!(after, rebuilt);

    // Collapse again.
    if let Entry::Tool(tool) = &mut entries[1] {
        tool.expanded = false;
    }
    cache.resplice_entries([1]);
    let mut collapsed = Vec::new();
    cache.extend_visible_lines(
        &entries,
        s,
        HistoryLineSlice {
            start: 0,
            count: usize::MAX,
        },
        &mut collapsed,
        &no_images,
    );
    assert_eq!(collapsed.len(), total_before);
}

// Covers: per-entry image-height flags keep soft image-budget updates from
// re-rendering text-only entries.
// Owner: history line cache
#[test]
fn image_height_only_change_uses_cached_dependency_flags() {
    use image::{DynamicImage, ImageFormat};
    use ratatui_image::picker::{Picker, ProtocolType};
    use std::io::Cursor;

    let image = {
        let rgba = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            300,
            600,
            image::Rgba([20, 40, 60, 255]),
        ));
        let mut bytes = Cursor::new(Vec::new());
        rgba.write_to(&mut bytes, ImageFormat::Png).unwrap();
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(ProtocolType::Kitty);
        FeedImage::load(
            &rho_sdk::tool::ToolAsset::new("image/png", bytes.into_inner()),
            &picker,
        )
        .unwrap()
    };
    let tool = Entry::Tool(crate::tui::ToolEntry::new(
        rho_protocol::display::ToolCard::new(
            rho_protocol::display::ToolCardStatus::Ok,
            rho_protocol::display::ToolFamily::Default,
            rho_protocol::display::ToolHeader::call("read_file photo.png", None),
        ),
        false,
        Some(image),
        None,
    ));
    let mut cache = HistoryLineCache::default();
    let entries = vec![
        Entry::User("prompt".into()),
        Entry::Assistant("text only".into()),
        tool,
    ];
    let mut base = settings(80);
    let _ = cache.line_count(&entries, base, &no_images);
    assert_eq!(
        cache
            .entries
            .iter()
            .map(|entry| entry.depends_on_image_height)
            .collect::<Vec<_>>(),
        vec![false, false, true]
    );

    let renders_before = cache.entry_render_count();
    base.max_image_height = base.max_image_height.saturating_add(8);
    let _ = cache.line_count(&entries, base, &no_images);
    assert_eq!(
        cache.entry_render_count(),
        renders_before + 1,
        "only the image-bearing entry must resplice when the budget moves"
    );
}

// Covers: mouse hit-testing still maps lines to entries after binary search.
// Owner: history line cache
#[test]
fn entry_index_at_line_finds_ranges_across_transcript() {
    let mut cache = HistoryLineCache::default();
    let entries = vec![
        Entry::User("one".into()),
        Entry::Assistant("two\nthree".into()),
        Entry::Notice("four".into()),
    ];
    let s = settings(40);
    let total = cache.line_count(&entries, s, &no_images);
    assert!(total > 3);
    assert_eq!(
        cache.entry_index_at_line(&entries, s, 0, &no_images),
        Some(0)
    );
    let assistant_start = cache.entry_ranges[1].start;
    assert_eq!(
        cache.entry_index_at_line(&entries, s, assistant_start, &no_images),
        Some(1)
    );
    let last_line = total.saturating_sub(1);
    assert_eq!(
        cache.entry_index_at_line(&entries, s, last_line, &no_images),
        Some(2)
    );
    assert_eq!(
        cache.entry_index_at_line(&entries, s, total + 5, &no_images),
        None
    );
}

// Covers: resume-style unmeasured transcripts must wrap only a tail, not 0..n.
// Owner: history line cache
#[test]
fn ensure_suffix_does_not_render_unmeasured_prefix() {
    let mut cache = HistoryLineCache::default();
    let entries = (0..20)
        .map(|index| Entry::User(format!("message {index}")))
        .collect::<Vec<_>>();
    cache.mark_unmeasured(entries.len());

    cache.ensure_suffix(&entries, settings(80), 9, &no_images);

    // Each user entry is one content line + trailing blank (2 rows).
    assert_eq!(cache.line_count(&entries, settings(80), &no_images), 10);
    assert_eq!(cache.entry_render_count(), 5);
    let first_visible = cache
        .entry_index_at_line(&entries, settings(80), 0, &no_images)
        .expect("measured suffix starts at line 0");
    assert_eq!(first_visible, 15);
    assert_eq!(cache.entry_line_range(first_visible), Some(0..2));
    assert_eq!(cache.entry_line_range(0), None);
}

// Covers: scrolling above the measured suffix must wrap earlier entries only.
// Owner: history line cache
#[test]
fn grow_prefix_renders_earlier_entries_and_shifts_line_zero() {
    let mut cache = HistoryLineCache::default();
    let entries = (0..20)
        .map(|index| Entry::User(format!("message {index}")))
        .collect::<Vec<_>>();
    cache.mark_unmeasured(entries.len());
    cache.ensure_suffix(&entries, settings(80), 9, &no_images);
    let rendered = cache.entry_render_count();
    let prepended = cache.grow_prefix(&entries, settings(80), 4, &no_images);

    assert_eq!(prepended, 4);
    assert_eq!(cache.entry_render_count(), rendered + 2);
    assert_eq!(cache.line_count(&entries, settings(80), &no_images), 14);
    assert_eq!(
        cache.entry_index_at_line(&entries, settings(80), 0, &no_images),
        Some(13)
    );
}

// Covers: transcript search reuses its matches only while measured rows hold
// still, so spinner frames skip the scan but a growing stream does not.
// Owner: history line cache
#[test]
fn revision_moves_only_when_measured_rows_change() {
    let mut cache = HistoryLineCache::default();
    let mut entries = (0..20)
        .map(|index| Entry::User(format!("message {index}")))
        .collect::<Vec<_>>();
    cache.mark_unmeasured(entries.len());
    cache.ensure_suffix(&entries, settings(80), 9, &no_images);
    let measured = cache.revision();

    cache.line_count(&entries, settings(80), &no_images);
    cache.grow_prefix(&entries, settings(80), 4, &no_images);
    assert_eq!(cache.revision(), measured, "idle frame or prepended rows");

    entries.push(Entry::Assistant("streamed".into()));
    cache.line_count(&entries, settings(80), &no_images);
    let appended = cache.revision();
    assert_ne!(appended, measured, "appended entry");

    let Some(Entry::Assistant(text)) = entries.last_mut() else {
        unreachable!();
    };
    text.push_str(" text");
    cache.entry_appended(entries.len() - 1);
    cache.line_count(&entries, settings(80), &no_images);
    assert_ne!(cache.revision(), appended, "stream growing in place");
}
