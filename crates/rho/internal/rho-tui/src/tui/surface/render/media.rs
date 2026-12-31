//! An `Image`, a `Video` or an `AudioPlayer`: two lines that say what it is
//! and where, or the picture where the terminal draws it.

use super::{clip_line, secondary, wrapped, Block, Line, Node, Painter, Span, Theme};
use crate::tui::{
    feed_image::{FeedImage, RenderedImagePlacement},
    markdown_image::MAX_MARKDOWN_IMAGE_CACHE_BYTES,
    surface::{
        pictures::Picture,
        tree::{MediaKind, PictureSize},
    },
};

/// The cells a picture is drawn into, known before its file is read, so that
/// nothing moves when it arrives.
struct PictureBox {
    rows: usize,
    columns: usize,
}

impl Painter<'_> {
    pub(super) fn media(
        &self,
        kind: MediaKind,
        description: &str,
        url: &str,
        width: usize,
    ) -> Block {
        let Some((image, PictureBox { rows, columns })) = self.boxed(kind, url, width) else {
            let mut lines = media_lines(kind, description, url, width);
            let drawable = matches!(kind, MediaKind::Image(Some(_)));
            if drawable && self.picture(url) == Some(&Picture::NoRoom) {
                let most = MAX_MARKDOWN_IMAGE_CACHE_BYTES / (1024 * 1024);
                let why = format!("Not drawn: other open pictures take {most} MiB, the most.");
                lines.extend(wrapped(&why, width, secondary()));
            }
            return Block::plain(self.lead(lines, /*focus*/ None, /*at*/ 0));
        };
        let mut lines = vec![Line::default(); rows];
        if image.is_none() {
            let reading = Line::from(Span::styled("Loading picture…", Theme::dim()));
            lines[0] = clip_line(reading, columns);
        }
        if !description.is_empty() {
            lines.extend(wrapped(description, width, secondary()));
        }
        let left = self.gutter();
        let place = |image: &FeedImage| RenderedImagePlacement {
            image: image.clone(),
            rows: 0..rows,
            columns: left..left + columns,
        };
        Block {
            pictures: image.map(place).into_iter().collect(),
            ..Block::plain(self.lead(lines, /*focus*/ None, /*at*/ 0))
        }
    }

    /// Whether `node` is a picture that is drawn, or will be once it is read.
    pub(super) fn keeps_picture(&self, node: &Node) -> bool {
        matches!(node, Node::Media { kind, url, .. }
            if self.picture_width(*kind, url, /*width*/ 1).is_some())
    }

    /// The width a drawn picture asks for, or `None` where lines stand for it.
    pub(super) fn picture_width(&self, kind: MediaKind, url: &str, width: usize) -> Option<usize> {
        let (_, shape) = self.boxed(kind, url, width)?;
        Some(shape.columns)
    }

    /// The box of an `Image` that is drawn, and its picture once it is read.
    fn boxed(
        &self,
        kind: MediaKind,
        url: &str,
        width: usize,
    ) -> Option<(Option<&FeedImage>, PictureBox)> {
        let MediaKind::Image(Some(size)) = kind else {
            return None;
        };
        let image = match self.picture(url)? {
            Picture::Reading => None,
            Picture::Ready(image) => Some(image),
            Picture::NoRoom => return None,
        };
        Some((image, self.picture_box(size, width)))
    }

    fn picture(&self, url: &str) -> Option<&Picture> {
        self.view.pictures.as_ref()?.get(url)
    }

    /// The box of a picture in `width` cells: Rho UI's for its size, at 16
    /// pixels a rem and 20 a row. A large one is as high as the window allows.
    fn picture_box(&self, size: PictureSize, width: usize) -> PictureBox {
        let (most, shape) = match size {
            PictureSize::Small => (4, Some((8, 5))),
            PictureSize::Medium => (8, Some((8, 5))),
            PictureSize::Large => (self.picture_rows, Some((7, 4))),
            PictureSize::Header => (8, None),
        };
        let most = most.min(self.picture_rows);
        let Some((wide, high)) = shape else {
            return PictureBox {
                rows: most,
                columns: width,
            };
        };
        let (cell_width, cell_height) = self
            .view
            .pictures
            .as_ref()
            .map_or((1, 2), |shown| shown.cell);
        let across = usize::from(cell_width.max(1)) * high;
        let down = usize::from(cell_height.max(1)) * wide;
        let columns = (most * down).div_ceil(across).min(width);
        PictureBox {
            rows: (columns * across).div_ceil(down).clamp(1, most),
            columns,
        }
    }
}

fn media_lines(kind: MediaKind, description: &str, url: &str, width: usize) -> Vec<Line<'static>> {
    let kind = match kind {
        MediaKind::Image(_) => "Image",
        MediaKind::Audio => "Audio",
        MediaKind::Video => "Video",
    };
    let title = if description.is_empty() {
        kind.to_string()
    } else {
        format!("{kind}  {description}")
    };
    let mut lines = wrapped(&title, width, Theme::text());
    lines.extend(wrapped(url, width, secondary()));
    lines
}
