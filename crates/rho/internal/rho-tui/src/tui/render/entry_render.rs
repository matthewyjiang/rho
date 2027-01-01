use super::*;
use crate::tui::{feed_image::RenderedImagePlacements, path_links::PathLinker, Entry};
use ratatui::text::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum TrailingBlank {
    Include,
    Omit,
}

impl TrailingBlank {
    pub(in crate::tui) fn is_included(self) -> bool {
        match self {
            Self::Include => true,
            Self::Omit => false,
        }
    }
}

pub(in crate::tui) fn entry_lines(
    entry: &Entry,
    width: usize,
    max_tool_output_lines: usize,
    max_image_height: u16,
) -> Vec<Line<'static>> {
    render_entry(entry, width, max_tool_output_lines, max_image_height).lines
}

pub(in crate::tui) fn render_entry(
    entry: &Entry,
    width: usize,
    max_tool_output_lines: usize,
    max_image_height: u16,
) -> RenderedEntry {
    render_entry_with_options(
        entry,
        width,
        max_tool_output_lines,
        max_image_height,
        TrailingBlank::Include,
        &mut PathLinker::off(),
    )
}

/// The standard transcript centers live and saved surfaces alike.
pub(in crate::tui) fn render_surface(
    view: &crate::tui::surface::SurfaceView,
    width: usize,
    max_image_height: u16,
) -> crate::tui::surface::Block {
    let inner = padded_content_width(width);
    let gutter = crate::tui::surface::leading_gutter(inner);
    let mut block = crate::tui::surface::surface_layout(view, inner, max_image_height);
    block.lines = block
        .lines
        .into_iter()
        .map(|line| pad_line_with_gutter(line, gutter))
        .collect();
    block.pictures = block
        .pictures
        .into_iter()
        .map(|picture| picture.moved(/*rows*/ 0, gutter))
        .collect();
    block
}

/// Render an entry with an optional trailing spacer blank and no leading blank.
///
/// Spacing between transcript blocks comes from each entry's trailing blank.
/// Open stream tails omit that blank so a live continuation can abut the
/// committed content without a mid-message gap. `linker` links the paths it
/// knows to be files in assistant, user, and tool entries.
pub(in crate::tui) fn render_entry_with_options(
    entry: &Entry,
    width: usize,
    max_tool_output_lines: usize,
    max_image_height: u16,
    trailing_blank: TrailingBlank,
    linker: &mut PathLinker<'_>,
) -> RenderedEntry {
    let inner_width = padded_content_width(width);
    let RenderedEntry {
        decoration_rows,
        mut lines,
        code_blocks,
        image_sources,
        image_rows,
        links,
        image_placement,
    } = match entry {
        Entry::Assistant(assistant) => render_markdown_entry_with_summary(
            &assistant.text,
            width,
            inner_width,
            |text, width| render_assistant_content_linked(text, width, linker),
            assistant
                .receipt
                .map(crate::tui::turn_end::TurnReceipt::text),
            Theme::dim(),
        ),
        Entry::Reasoning(reasoning) => render_markdown_entry_with_summary(
            &reasoning.text,
            width,
            inner_width,
            render_reasoning_content,
            reasoning
                .thought_for
                .map(crate::tui::elapsed::thought_summary),
            Theme::dim().add_modifier(Modifier::DIM),
        ),
        Entry::Surface(surface) => surface
            .view
            .as_ref()
            .map(|view| {
                let block = render_surface(view, width, max_image_height);
                RenderedEntry {
                    lines: block.lines,
                    image_placement: RenderedImagePlacements::new(block.pictures),
                    ..RenderedEntry::default()
                }
            })
            .unwrap_or_default(),
        Entry::Said(said) => render_said(said, width, linker),
        _ => {
            let mut lines = Vec::new();
            let mut links = Vec::new();
            render_non_assistant_entry(
                &mut lines,
                &mut links,
                entry,
                inner_width,
                max_tool_output_lines,
                linker,
            );
            RenderedEntry {
                lines,
                links,
                ..RenderedEntry::default()
            }
        }
    };

    let image_placement = image_placement
        .or_else(|| reserve_entry_image_rows(&mut lines, entry, inner_width, max_image_height));
    // Trailing spacer separates transcript blocks. User messages keep their
    // background on content rows only so the spacer does not grow an empty
    // highlighted band below the prompt. Strip underline so a lead-in link
    // does not paint a full-width rule under the blank row.
    let spacer_style = match entry {
        crate::tui::Entry::Tool(_) => Theme::tool_card_padding(),
        crate::tui::Entry::User(_) => Style::default(),
        crate::tui::Entry::Assistant(_)
        | crate::tui::Entry::Said(_)
        | crate::tui::Entry::Reasoning(_)
        | crate::tui::Entry::Surface(_)
        | crate::tui::Entry::Reaction(_)
        | crate::tui::Entry::Notice(_)
        | crate::tui::Entry::Alert(_)
        | crate::tui::Entry::Changelog(_)
        | crate::tui::Entry::Error(_) => lines
            .first()
            .and_then(|line| line.spans.first())
            .map(|span| chrome_edge_style(span.style))
            .unwrap_or_default(),
    };
    let mut padded = Vec::with_capacity(lines.len() + usize::from(trailing_blank.is_included()));
    let gutter = TRANSCRIPT_LEADING_GUTTER;
    if matches!(entry, Entry::Surface(_)) {
        padded.extend(lines);
    } else {
        padded.extend(lines.into_iter().map(pad_display_line));
    }
    if trailing_blank.is_included()
        && !matches!(entry, Entry::Said(said) if said.by == crate::tui::bot_talk::Speaker::Quote)
    {
        padded.push(styled_blank_line(width, spacer_style));
    }
    RenderedEntry {
        decoration_rows,
        lines: padded,
        code_blocks,
        image_placement,
        image_sources,
        image_rows,
        links: links.iter().map(|link| link.shifted(0, gutter)).collect(),
    }
}

fn render_markdown_entry_with_summary(
    text: &str,
    width: usize,
    inner_width: usize,
    render_content: impl FnOnce(&str, usize) -> RenderedEntry,
    summary: Option<String>,
    summary_style: Style,
) -> RenderedEntry {
    let mut rendered = if text.is_empty() {
        RenderedEntry::default()
    } else {
        render_content(text, width)
    };
    if let Some(summary) = summary {
        // Keep the dim receipt off the last content row so short replies
        // do not sit flush against `Stopped after` / `Thought for`.
        if !rendered.lines.is_empty() {
            rendered
                .lines
                .push(Line::from(Span::styled(String::new(), summary_style)));
        }
        push_wrapped_text(
            &mut rendered.lines,
            &summary,
            inner_width,
            summary_style,
            LineFill::Natural,
        );
    }
    rendered
}

pub(in crate::tui) fn apply_markdown_images(
    rendered: &mut RenderedEntry,
    images: &[(usize, FeedImage)],
    width: usize,
    max_image_height: u16,
) {
    if images.is_empty() {
        return;
    }

    let image_width = padded_content_width(width);
    // Each image grows its one fallback row to its height, moving later rows down.
    let rows_added_above = |row: usize| -> usize {
        images
            .iter()
            .filter_map(|(source_index, image)| {
                rendered
                    .image_rows
                    .get(*source_index)
                    .filter(|&&image_row| image_row < row)
                    .map(|_| {
                        image
                            .height_for_width(image_width, max_image_height)
                            .saturating_sub(1)
                    })
            })
            .sum::<usize>()
    };
    for block in &mut rendered.code_blocks {
        block.top_line = block
            .top_line
            .saturating_add(rows_added_above(block.top_line));
    }
    for link in &mut rendered.links {
        link.row = link.row.saturating_add(rows_added_above(link.row));
    }

    // Content starts at row 0; the trailing spacer sits after content.
    if let Some(placements) = reserve_markdown_image_rows(
        &mut rendered.lines,
        &rendered.image_rows,
        images,
        image_width,
        max_image_height,
    ) {
        rendered.image_placement = Some(placements);
    }
}
