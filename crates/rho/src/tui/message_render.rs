use super::{
    markdown::{render_markdown_linked, CodeFenceState},
    path_links::PathLinker,
    render::padded_content_width,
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
        lines: rendered.lines,
        code_blocks: rendered.code_blocks,
        image_placement: None,
        image_sources: rendered.image_sources,
        image_rows: rendered.image_rows,
        links: rendered.links,
    }
}

pub(super) fn render_reasoning_content(text: &str, width: usize) -> RenderedEntry {
    let mut rendered = render_assistant_content(text, width);
    Theme::reasoning_output(&mut rendered.lines);
    rendered
}
