//! The private chat. All offsets are terminal cells relative to its pane.

use std::time::Duration;

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use super::{Said, Spacing, Speaker, Transcript};
use crate::tui::{
    activity::LoadingSpinner,
    feed_image::RenderedImagePlacements,
    history_cache::HistoryRenderSettings,
    message_render::{quote_line, render_assistant_content_linked, render_said},
    path_links::PathLinker,
    render::{
        self, display_width, pad_spaces, padded_content_width, spans_display_width, LineFill,
        TrailingBlank, TRANSCRIPT_LEADING_GUTTER as EDGE,
    },
    rendered_entry::RenderedEntry,
    surface::{self, Block, SurfaceView},
    Entry, Theme,
};

// Two spaces on both sides, as on the controls of a surface.
const INSET: usize = 2;

impl Transcript {
    pub(in crate::tui) fn surface_renderer(self) -> impl Fn(&SurfaceView, usize, u16) -> Block {
        move |view, width, height| match self {
            Self::Chat(spacing) => card(view, width, height, spacing),
            Self::Standard | Self::Channel => render::render_surface(view, width, height),
        }
    }
}

/// Half rows supply their own spacing. Compact messages share a spacer
/// with any attached quote or reaction.
pub(in crate::tui) fn joined(entry: &Entry, next: Option<&Entry>, spacing: Spacing) -> bool {
    if spacing == Spacing::Padded {
        return matches!(entry, Entry::User(_))
            || matches!(entry, Entry::Said(said) if said.by != Speaker::Other);
    }
    matches!(entry, Entry::Said(said) if said.by == Speaker::Quote)
        || (matches!(entry, Entry::User(_))
            && matches!(next, Some(Entry::Said(said)) if said.by == Speaker::Reaction))
}

pub(in crate::tui) fn render_entry(
    entry: &Entry,
    settings: HistoryRenderSettings,
    spacing: Spacing,
    trailing_blank: TrailingBlank,
    linker: &mut PathLinker<'_>,
    load_images: impl FnOnce(&mut RenderedEntry, usize),
) -> RenderedEntry {
    let HistoryRenderSettings {
        width,
        max_tool_output_lines,
        max_image_height,
        ..
    } = settings;
    // Leave the opposite quarter clear, even for wrapped messages. On a wide
    // screen use the same reading width as a form.
    let outer = padded_content_width(width);
    let body = (outer - outer / 4)
        .min(surface::MAX_WIDTH)
        .saturating_sub(2 * INSET)
        .max(1);
    let mut content = match entry {
        Entry::User(text) => {
            let mut content = RenderedEntry::default();
            render::push_user_message(
                &mut content.lines,
                &mut content.links,
                text,
                body,
                linker,
                LineFill::Natural,
            );
            bubble(&mut content, Side::Person, width, spacing);
            content
        }
        Entry::Said(said) => message(said, body, width, spacing, linker, load_images),
        Entry::Surface(surface) => {
            let Some(view) = &surface.view else {
                return RenderedEntry::default();
            };
            let block = card(view, width, max_image_height, spacing);
            RenderedEntry {
                decoration_rows: block.decoration_rows,
                lines: block.lines,
                image_placement: RenderedImagePlacements::new(block.pictures),
                ..Default::default()
            }
        }
        Entry::Tool(_)
        | Entry::Assistant(_)
        | Entry::Reasoning(_)
        | Entry::Alert(_)
        | Entry::Reaction(_)
        | Entry::Notice(_)
        | Entry::Error(_)
        | Entry::Changelog(_) => {
            let mut rendered = render::render_entry_with_options(
                entry,
                width,
                max_tool_output_lines,
                max_image_height,
                trailing_blank,
                linker,
            );
            load_images(&mut rendered, width);
            return rendered;
        }
    };
    if trailing_blank.is_included() {
        content.lines.push(Line::default());
    }
    content
}

fn message(
    said: &Said,
    body: usize,
    width: usize,
    spacing: Spacing,
    linker: &mut PathLinker<'_>,
    load_images: impl FnOnce(&mut RenderedEntry, usize),
) -> RenderedEntry {
    let mut content = match said.by {
        Speaker::Bot | Speaker::Unsent => {
            render_assistant_content_linked(&said.text, body + 2, linker)
        }
        Speaker::Reaction => {
            return RenderedEntry {
                lines: vec![reaction(&said.text, width)],
                ..Default::default()
            }
        }
        Speaker::Quote => {
            let mut line = quote_line(&said.text, body);
            let left = width.saturating_sub(EDGE + INSET + spans_display_width(&line.spans));
            line.spans.insert(0, Span::raw(pad_spaces(left)));
            return RenderedEntry {
                lines: vec![line],
                ..Default::default()
            };
        }
        Speaker::Other => return render_said(said, width, linker),
    };
    if said.by == Speaker::Unsent {
        content.lines.extend(render::wrap_text_lines(
            "not sent as a message",
            body,
            Theme::dim_italic(),
        ));
    }
    // Reserve the picture at the same width as the Markdown, before the
    // bubble fills the reserved rows and moves everything into place.
    load_images(&mut content, body + 2);
    bubble(&mut content, Side::Bot, width, spacing);
    if let Some(emoji) = said.post.as_ref().and_then(|post| post.emoji()) {
        content
            .lines
            .push(Line::raw(format!("{}{emoji}", pad_spaces(EDGE + INSET))));
    }
    content
}

fn reaction(emoji: &str, width: usize) -> Line<'static> {
    let left = width.saturating_sub(EDGE + INSET + display_width(emoji));
    Line::raw(format!("{}{emoji}", pad_spaces(left)))
}

fn widest(lines: &[Line<'_>]) -> usize {
    lines
        .iter()
        .map(|line| spans_display_width(&line.spans))
        .max()
        .unwrap_or_default()
}

enum Side {
    Person,
    Bot,
}

/// In a terminal without RGB samples, muted text and panel fill can both
/// be ANSI bright black. Use the panel text color for those spans.
fn on_panel(fill: Style, ink: Style) -> Style {
    let mut style = fill.patch(ink);
    if style.bg.is_some() && style.fg == style.bg {
        style.fg = fill.fg;
    }
    style
}

fn bubble(content: &mut RenderedEntry, side: Side, pane: usize, spacing: Spacing) {
    let top = usize::from(spacing == Spacing::Padded);
    let mut width = widest(&content.lines);
    if let Some(pictures) = &mut content.image_placement {
        for picture in pictures.iter_mut() {
            width = width.max(picture.columns.len());
            picture.move_by(top, INSET);
        }
    }
    let (offset, fill) = match side {
        Side::Person => (
            padded_content_width(pane).saturating_sub(width + 2 * INSET),
            Theme::chat_prompt(),
        ),
        Side::Bot => (0, Theme::command_block()),
    };
    let left = EDGE + offset;
    for line in &mut content.lines {
        let slack = width.saturating_sub(spans_display_width(&line.spans));
        for span in &mut line.spans {
            span.style = match side {
                Side::Person => span.style.patch(fill),
                Side::Bot => on_panel(fill, span.style),
            };
        }
        line.spans.insert(0, Span::styled(pad_spaces(INSET), fill));
        line.spans.insert(0, Span::raw(pad_spaces(left)));
        line.spans
            .push(Span::styled(pad_spaces(slack + INSET), fill));
    }
    if spacing == Spacing::Padded {
        let edge = |glyph| {
            Line::from(vec![
                Span::raw(pad_spaces(left)),
                cap(glyph, width + 2 * INSET, fill),
            ])
        };
        content.lines.insert(0, edge('▄'));
        content.lines.push(edge('▀'));
        content.decoration_rows = Box::new([0, content.lines.len() - 1]);
    }
    for link in &mut content.links {
        *link = link.shifted(top, left + INSET);
    }
    // The history cache accounts for the common leading gutter.
    for block in &mut content.code_blocks {
        block.top_line += top;
        block.copy_columns.start += offset + INSET;
        block.copy_columns.end += offset + INSET;
    }
}

fn cap(glyph: char, width: usize, fill: Style) -> Span<'static> {
    Span::styled(
        glyph.to_string().repeat(width),
        Style::default().fg(fill.bg.unwrap_or_default()),
    )
}

/// Keep the same row geometry as a framed surface so keyboard focus and
/// section markers never move relative to their controls.
fn card(view: &SurfaceView, width: usize, height: u16, spacing: Spacing) -> Block {
    surface::layout_with_frame(
        view,
        padded_content_width(width),
        height,
        (!view.answered).then_some("  Alt+U to use this card"),
        |content, _, _| {
            let fill = Theme::command_block();
            let mut block = Block::default();
            block.lines.push(Line::default());
            block.append(content);
            block.lines.push(Line::default());
            let pictures = block
                .pictures
                .iter()
                .map(|p| p.columns.end)
                .max()
                .unwrap_or_default();
            // Controls already carry their two-cell keyboard marker on the left.
            let width = widest(&block.lines).max(pictures) + INSET;
            for line in &mut block.lines {
                let pad = width.saturating_sub(spans_display_width(&line.spans));
                for span in &mut line.spans {
                    span.style = on_panel(fill, span.style);
                }
                line.spans.push(Span::styled(pad_spaces(pad), fill));
            }
            if spacing == Spacing::Padded {
                block.decoration_rows = Box::new([0, block.lines.len() - 1]);
                block.lines[0] = Line::from(cap('▄', width, fill));
                *block.lines.last_mut().unwrap() = Line::from(cap('▀', width, fill));
            }
            block
        },
    )
    .indented(EDGE)
}

pub(in crate::tui) fn typing(elapsed: Duration) -> Line<'static> {
    let fill = Theme::command_block();
    let mut spans = vec![
        Span::raw(pad_spaces(EDGE)),
        Span::styled(pad_spaces(INSET), fill),
    ];
    let active = elapsed.as_millis() / LoadingSpinner::FRAME_INTERVAL.as_millis() % 3;
    for dot in 0..3 {
        let style = if dot == active {
            fill
        } else {
            fill.patch(Theme::activity_rail_dim())
        };
        spans.push(Span::styled("●", style));
    }
    spans.push(Span::styled(pad_spaces(INSET), fill));
    Line::from(spans)
}
