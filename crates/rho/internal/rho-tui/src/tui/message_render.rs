use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use super::{
    bot_talk::{Said, Speaker},
    markdown::{render_markdown_linked, CodeFenceState},
    path_links::PathLinker,
    render::{display_width, padded_content_width, truncate_one_line, wrap_text_lines},
    rendered_entry::RenderedEntry,
    theme::Theme,
};

pub(super) fn render_assistant_content(text: &str, width: usize) -> RenderedEntry {
    render_assistant_content_linked(text, width, &mut PathLinker::off())
}

/// [`render_assistant_content`], linking the paths `linker` knows to be files.
pub(super) fn render_assistant_content_linked(
    text: &str,
    width: usize,
    linker: &mut PathLinker<'_>,
) -> RenderedEntry {
    let mut state = CodeFenceState::default();
    let rendered = render_markdown_linked(text, padded_content_width(width), &mut state, linker);
    RenderedEntry {
        decoration_rows: Box::default(),
        lines: rendered.lines,
        code_blocks: rendered.code_blocks,
        image_placement: None,
        image_sources: rendered.image_sources,
        image_rows: rendered.image_rows,
        links: rendered.links,
    }
}

pub(super) fn quote_line(text: &str, width: usize) -> Line<'static> {
    Line::styled(truncate_one_line(&format!("│ {text}"), width), Theme::dim())
}

/// The name of who said it over what they said, two columns in. A reaction is
/// one line, the emoji before the name.
pub(super) fn render_said(
    Said {
        name,
        text,
        by,
        post,
    }: &Said,
    width: usize,
    linker: &mut PathLinker<'_>,
) -> RenderedEntry {
    const INDENT: &str = "  ";
    let inner = padded_content_width(width.saturating_sub(INDENT.len()));
    let plain = |text, style| RenderedEntry {
        lines: wrap_text_lines(text, inner, style),
        ..RenderedEntry::default()
    };
    let mut rendered = match by {
        Speaker::Quote => {
            return RenderedEntry {
                lines: vec![quote_line(text, padded_content_width(width))],
                ..RenderedEntry::default()
            }
        }
        Speaker::Other => plain(text, Style::default()),
        Speaker::Reaction => {
            let emoji = truncate_one_line(text, inner);
            let name = truncate_one_line(name, inner.saturating_sub(display_width(&emoji) + 1));
            let emoji = Span::raw(format!("{INDENT}{emoji} "));
            return RenderedEntry {
                lines: vec![Line::from(vec![emoji, Span::styled(name, Theme::brand())])],
                ..RenderedEntry::default()
            };
        }
        Speaker::Bot | Speaker::Unsent if text.is_empty() => RenderedEntry::default(),
        Speaker::Bot | Speaker::Unsent => {
            render_assistant_content_linked(text, width.saturating_sub(INDENT.len()), linker)
        }
    };
    if *by == Speaker::Unsent {
        let note = plain("not sent as a message", Theme::dim_italic());
        rendered.lines.extend(note.lines);
    }
    for line in &mut rendered.lines {
        line.spans.insert(0, Span::raw(INDENT));
    }
    if let Some(emoji) = post.as_ref().and_then(|post| post.emoji()) {
        let mark = truncate_one_line(&format!("You {emoji}"), inner);
        rendered
            .lines
            .push(Line::styled(format!("{INDENT}{mark}"), Theme::dim()));
    }
    let name = truncate_one_line(name, padded_content_width(width));
    let style = match by {
        Speaker::Quote | Speaker::Other => Style::default().add_modifier(Modifier::BOLD),
        Speaker::Bot | Speaker::Unsent | Speaker::Reaction => Theme::brand(),
    };
    let name = Line::from(Span::styled(name, style));
    rendered.lines.insert(0, name);
    for block in &mut rendered.code_blocks {
        block.top_line += 1;
        block.copy_columns.start += INDENT.len();
        block.copy_columns.end += INDENT.len();
    }
    for row in &mut rendered.image_rows {
        *row += 1;
    }
    let links = rendered.links.iter();
    rendered.links = links.map(|link| link.shifted(1, INDENT.len())).collect();
    rendered
}

pub(super) fn render_reasoning_content(text: &str, width: usize) -> RenderedEntry {
    let mut rendered = render_assistant_content(text, width);
    Theme::reasoning_output(&mut rendered.lines);
    rendered
}
