use ratatui::text::Line;

use super::{
    feed_image::RenderedImagePlacements, markdown::MarkdownCodeBlock,
    markdown_image::MarkdownImageSource, text_links::RowLink,
};

#[derive(Default)]
pub(super) struct RenderedEntry {
    /// Rows drawn as decoration, not part of the selectable text.
    pub(super) decoration_rows: Box<[usize]>,
    pub(super) lines: Vec<Line<'static>>,
    pub(super) code_blocks: Vec<MarkdownCodeBlock>,
    pub(super) image_placement: Option<RenderedImagePlacements>,
    /// Standalone `![alt](path)` references found in assistant markdown.
    pub(super) image_sources: Vec<MarkdownImageSource>,
    /// Rendered fallback rows corresponding to `image_sources`.
    pub(super) image_rows: Vec<usize>,
    /// Linked paths, by row of `lines` and display column.
    pub(super) links: Vec<RowLink>,
}
