use std::{cell::RefCell, fmt, ops::Range, rc::Rc};

use crossterm::style::Colored;
use image::{
    error::{DecodingError, ImageFormatHint},
    DynamicImage, ImageError,
};
use ratatui::{
    layout::{Rect, Size},
    text::Line,
    Frame,
};
use ratatui_image::{
    picker::{Picker, ProtocolType},
    sliced::{SignedPosition, SlicedImage, SlicedProtocol},
    FontSize, Resize,
};
use rho_sdk::tool::ToolAsset;

use super::{handled_panic, render::TRANSCRIPT_LEADING_GUTTER};

/// Compact-terminal floor so reserved images stay paintable in short panes.
pub(super) const COMPACT_IMAGE_HEIGHT: u16 = 12;
/// Floor for reserved feed-image rows so wide images stay readable.
pub(super) const MIN_IMAGE_HEIGHT: u16 = 16;
/// Ceiling so one image cannot dominate the transcript.
pub(super) const MAX_IMAGE_HEIGHT: u16 = 40;
/// Mid band and default when terminal height is unknown (tests, recovery).
pub(super) const DEFAULT_IMAGE_HEIGHT: u16 = 24;
/// Tall-but-not-max band between default and ceiling.
pub(super) const TALL_IMAGE_HEIGHT: u16 = 32;
/// Max rows for an image preview above the composer text.
pub(super) const COMPOSER_IMAGE_HEIGHT: u16 = 6;

/// Sizes of one image kept ready to draw: a surface can show a file small and
/// large in one frame, and making either anew sends its pixels again.
const MAX_SIZES_KEPT: usize = 4;

/// Terminal-height floors and the feed-image band each floor unlocks.
///
/// One table owns both preferred terminal budgeting and content-cap
/// quantization so the tiers cannot drift apart.
const FEED_IMAGE_HEIGHT_TIERS: [(usize, u16); 5] = [
    (0, COMPACT_IMAGE_HEIGHT),
    (25, MIN_IMAGE_HEIGHT),
    (37, DEFAULT_IMAGE_HEIGHT),
    (53, TALL_IMAGE_HEIGHT),
    (69, MAX_IMAGE_HEIGHT),
];

/// Max rows one feed image may reserve, from terminal height bands.
///
/// Discrete tiers keep the preferred budget stable across small layout shifts.
/// Call [`feed_image_height_budget`] to also cap by the live history content
/// viewport so a reservation never exceeds what can fully paint.
pub(super) fn max_feed_image_height(terminal_height: usize) -> u16 {
    let mut band = COMPACT_IMAGE_HEIGHT;
    for &(min_terminal_height, next_band) in &FEED_IMAGE_HEIGHT_TIERS {
        if terminal_height >= min_terminal_height {
            band = next_band;
        } else {
            break;
        }
    }
    band
}

/// Preferred terminal-height band, capped by the live history content viewport.
///
/// When `history_content_height` is zero (unknown geometry), the preferred band
/// is kept so tests and recovery budgeting stay deterministic. A nonzero content
/// height never allows a reservation taller than the visible content rows, so
/// [`visible_image_placements`] can still return a fully paintable block after
/// composer chrome shrinks the pane.
///
/// The content cap snaps down to the same discrete bands as
/// [`max_feed_image_height`] (or the raw height when below the compact floor).
/// Without that snap, a one-row composer or activity change rewrites
/// `max_image_height` and forces a full transcript line-cache rebuild.
pub(super) fn feed_image_height_budget(
    terminal_height: usize,
    history_content_height: usize,
) -> u16 {
    let preferred = if terminal_height == 0 {
        DEFAULT_IMAGE_HEIGHT
    } else {
        max_feed_image_height(terminal_height)
    };
    if history_content_height == 0 {
        preferred
    } else {
        preferred.min(quantize_content_image_cap(history_content_height))
    }
}

/// Largest feed-image band that still fits in `history_content_height`.
///
/// Heights below [`COMPACT_IMAGE_HEIGHT`] stay exact so tiny panes keep a tight
/// paintable cap. Larger panes jump between the stable terminal bands.
pub(super) fn quantize_content_image_cap(history_content_height: usize) -> u16 {
    let height = u16::try_from(history_content_height)
        .unwrap_or(u16::MAX)
        .max(1);
    for &(_, band) in FEED_IMAGE_HEIGHT_TIERS.iter().rev() {
        if height >= band {
            return band;
        }
    }
    height
}

/// Row budget for fitting a feed or composer image into the terminal grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ImageRowBudget(u16);

impl ImageRowBudget {
    pub(super) fn get(self) -> u16 {
        self.0.max(1)
    }

    pub(super) fn feed(terminal_height: usize, history_content_height: usize) -> Self {
        Self(feed_image_height_budget(
            terminal_height,
            history_content_height,
        ))
    }

    pub(super) fn composer() -> Self {
        Self(COMPOSER_IMAGE_HEIGHT)
    }
}

#[derive(Clone)]
pub(super) struct FeedImage {
    inner: Rc<FeedImageState>,
}

struct FeedImageState {
    source: DynamicImage,
    picker: Picker,
    /// One for each size it is drawn at, the last drawn last. At most
    /// [`MAX_SIZES_KEPT`].
    protocols: RefCell<Vec<SlicedRenderState>>,
}

struct SlicedRenderState {
    size: Size,
    protocol: SlicedProtocol,
}

/// A decoded image that can cross a background task boundary before
/// terminal-specific render state is created on the UI thread.
pub(super) struct DecodedFeedImage {
    image: DynamicImage,
}

/// The same render state, not an equal picture.
impl PartialEq for FeedImage {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl fmt::Debug for FeedImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("FeedImage").finish_non_exhaustive()
    }
}

impl FeedImage {
    pub(super) fn load(asset: &ToolAsset, picker: &Picker) -> image::ImageResult<Self> {
        Self::decode(asset.bytes()).map(|image| image.to_feed_image(picker))
    }

    /// Decode and resize under the shared tool/display preview budgets. Every
    /// picture that can't be decoded is an error, whichever thread this runs on.
    pub(super) fn decode(bytes: &[u8]) -> image::ImageResult<DecodedFeedImage> {
        handled_panic::catch(|| rho_tools::decode_preview_image(bytes))
            .unwrap_or_else(|| {
                Err(ImageError::Decoding(DecodingError::new(
                    ImageFormatHint::Unknown,
                    "the picture could not be read",
                )))
            })
            .map(|image| DecodedFeedImage { image })
    }

    /// Decode a full-resolution base64 image under the shared bounds, then
    /// shrink to the feed thumbnail box. Safe to run on a worker thread.
    pub(super) fn decode_base64_preview(
        data: &str,
    ) -> Result<DecodedFeedImage, Base64ImageLoadError> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let bytes = STANDARD
            .decode(data.trim())
            .map_err(|_| Base64ImageLoadError::InvalidBase64)?;
        Self::decode(&bytes).map_err(Base64ImageLoadError::Decode)
    }

    /// Best-effort preview for attachments; decode failures leave the original usable.
    pub(super) async fn decode_base64_preview_async(data: String) -> Option<DecodedFeedImage> {
        tokio::task::spawn_blocking(move || Self::decode_base64_preview(&data).ok())
            .await
            .ok()
            .flatten()
    }

    pub(super) fn estimated_bytes(&self) -> usize {
        self.inner.source.as_bytes().len()
    }

    /// Whether it is the picture `decoded` holds.
    pub(super) fn shows(&self, decoded: &DecodedFeedImage) -> bool {
        self.inner.source == decoded.image
    }

    pub(super) fn height_for_width(&self, width: usize, max_height: u16) -> usize {
        usize::from(self.size_for(width, max_height).height.max(1))
    }

    pub(super) fn size_for(&self, width: usize, max_height: u16) -> Size {
        let available = Size::new(
            u16::try_from(width).unwrap_or(u16::MAX).max(1),
            max_height.max(1),
        );
        Resize::Fit(None).size_for(&self.inner.source, self.inner.picker.font_size(), available)
    }

    pub(super) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        self.render_partial(frame, area, usize::from(area.height), 0);
    }

    /// Render a fixed-size image while dropping rows outside the visible area.
    pub(super) fn render_partial(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        full_height: usize,
        skip_rows: usize,
    ) {
        let full_height = u16::try_from(full_height).unwrap_or(u16::MAX).max(1);
        let size = self.size_for(usize::from(area.width), full_height);
        let mut kept = self.inner.protocols.borrow_mut();
        if let Some(index) = kept.iter().position(|kept| kept.size == size) {
            let last = kept.remove(index);
            kept.push(last);
        } else {
            let Ok(protocol) = SlicedProtocol::new_with_resize(
                &self.inner.picker,
                self.inner.source.clone(),
                size,
                Resize::Fit(None),
            ) else {
                return;
            };
            if kept.len() == MAX_SIZES_KEPT {
                kept.remove(0);
            }
            kept.push(SlicedRenderState { size, protocol });
        }

        let Some(cached) = kept.last() else {
            return;
        };
        let skip_rows = i16::try_from(skip_rows)
            .unwrap_or(i16::MAX)
            .saturating_neg();
        frame.render_widget(
            SlicedImage::new(&cached.protocol, SignedPosition { x: 0, y: skip_rows }),
            area,
        );
    }
}

impl DecodedFeedImage {
    pub(super) fn estimated_bytes(&self) -> usize {
        self.image.as_bytes().len()
    }

    pub(super) fn to_feed_image(&self, picker: &Picker) -> FeedImage {
        FeedImage {
            inner: Rc::new(FeedImageState {
                source: self.image.clone(),
                picker: picker.clone(),
                protocols: RefCell::default(),
            }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Base64ImageLoadError {
    #[error("image was not valid base64")]
    InvalidBase64,
    #[error(transparent)]
    Decode(image::ImageError),
}

#[derive(Clone, Debug, Default)]
pub(super) struct RenderedImagePlacements {
    placements: Vec<RenderedImagePlacement>,
}

impl RenderedImagePlacements {
    pub(super) fn single(placement: RenderedImagePlacement) -> Self {
        Self {
            placements: vec![placement],
        }
    }

    pub(super) fn new(placements: Vec<RenderedImagePlacement>) -> Option<Self> {
        (!placements.is_empty()).then_some(Self { placements })
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = &mut RenderedImagePlacement> {
        self.placements.iter_mut()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &RenderedImagePlacement> {
        self.placements.iter()
    }
}

#[derive(Clone, Debug)]
pub(super) struct RenderedImagePlacement {
    pub(super) image: FeedImage,
    pub(super) rows: Range<usize>,
    pub(super) columns: Range<usize>,
}

impl RenderedImagePlacement {
    /// The placement in lines that start `rows` further up and `columns`
    /// further left.
    pub(super) fn moved(mut self, rows: usize, columns: usize) -> Self {
        self.move_by(rows, columns);
        self
    }

    pub(super) fn move_by(&mut self, rows: usize, columns: usize) {
        self.rows = self.rows.start + rows..self.rows.end + rows;
        self.columns = self.columns.start + columns..self.columns.end + columns;
    }

    /// The part of it in `window`, where `top` is the row its lines start at.
    pub(super) fn visible(
        &self,
        top: usize,
        window: &Range<usize>,
    ) -> Option<VisibleImagePlacement> {
        let rows = top + self.rows.start..top + self.rows.end;
        let start = rows.start.max(window.start);
        let end = rows.end.min(window.end);
        (start < end).then(|| VisibleImagePlacement {
            image: self.image.clone(),
            columns: self.columns.clone(),
            row: start - window.start,
            height: end - start,
            total_height: rows.len(),
            skip_rows: start - rows.start,
        })
    }
}

/// The columns of an image as wide as a padded transcript row's content.
fn content_columns(width: usize) -> Range<usize> {
    TRANSCRIPT_LEADING_GUTTER..TRANSCRIPT_LEADING_GUTTER + width
}

pub(super) fn reserve_image_rows(
    lines: &mut Vec<Line<'static>>,
    image: &FeedImage,
    width: usize,
    max_height: u16,
) -> RenderedImagePlacement {
    let start = lines.len();
    let height = image.height_for_width(width, max_height);
    lines.extend((0..height).map(|_| Line::raw("")));
    RenderedImagePlacement {
        image: image.clone(),
        rows: start..start + height,
        columns: content_columns(width),
    }
}

pub(super) fn reserve_optional_image_rows(
    lines: &mut Vec<Line<'static>>,
    image: Option<&FeedImage>,
    width: usize,
    max_height: u16,
) {
    if let Some(image) = image {
        reserve_image_rows(lines, image, width, max_height);
    }
}

/// Replaces loaded markdown image fallback rows with image placements. Images
/// retain their source indices, so failed loads cannot shift later images.
pub(super) fn reserve_markdown_image_rows(
    lines: &mut Vec<Line<'static>>,
    placeholder_rows: &[usize],
    images: &[(usize, FeedImage)],
    width: usize,
    max_height: u16,
) -> Option<RenderedImagePlacements> {
    let mut offset = 0usize;
    let mut placements = Vec::new();
    for (source_index, image) in images {
        let Some(&placeholder_row) = placeholder_rows.get(*source_index) else {
            continue;
        };
        let start = placeholder_row + offset;
        lines[start] = Line::raw("");
        let extra_rows = image.height_for_width(width, max_height).saturating_sub(1);
        lines.splice(start + 1..start + 1, (0..extra_rows).map(|_| Line::raw("")));
        placements.push(RenderedImagePlacement {
            image: image.clone(),
            rows: start..start + 1 + extra_rows,
            columns: content_columns(width),
        });
        offset += extra_rows;
    }
    RenderedImagePlacements::new(placements)
}

pub(super) fn reserve_entry_image_rows(
    lines: &mut Vec<Line<'static>>,
    entry: &super::Entry,
    width: usize,
    max_height: u16,
) -> Option<RenderedImagePlacements> {
    match entry {
        super::Entry::Tool(tool) => tool.image.as_ref().map(|image| {
            // Content starts at row 0; trailing spacer is after the image rows.
            RenderedImagePlacements::single(reserve_image_rows(lines, image, width, max_height))
        }),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(super) struct VisibleImagePlacement {
    pub(super) image: FeedImage,
    pub(super) columns: Range<usize>,
    pub(super) row: usize,
    /// Number of image rows inside the current viewport.
    pub(super) height: usize,
    /// Total rows occupied by the image before viewport clipping.
    pub(super) total_height: usize,
    /// Number of image rows above the current viewport.
    pub(super) skip_rows: usize,
}

fn load_optional_feed_image(
    picker: Option<&Picker>,
    asset: &ToolAsset,
) -> image::ImageResult<Option<FeedImage>> {
    let Some(picker) = picker else {
        return Ok(None);
    };
    FeedImage::load(asset, picker).map(Some)
}

impl super::App {
    pub(super) fn load_feed_image(
        &mut self,
        asset: &ToolAsset,
    ) -> image::ImageResult<Option<FeedImage>> {
        load_optional_feed_image(self.image_picker.as_ref(), asset)
    }

    pub(super) fn visible_history_image_placements(
        &mut self,
        width: usize,
        settings: super::history_cache::HistoryRenderSettings,
        start: usize,
        count: usize,
    ) -> Vec<VisibleImagePlacement> {
        if count == 0 {
            return Vec::new();
        }
        self.sync_open_stream_tail();
        let header_len = self.visible_session_header_len(width);
        let visible_header_lines = if start < header_len {
            count.min(header_len - start)
        } else {
            0
        };
        let transcript_start = start.saturating_sub(header_len);
        let transcript_count = count.saturating_sub(visible_header_lines);
        let cwd = self.info.runtime.cwd.clone();
        let mut placements =
            self.history
                .with_lines_and_images_mut(|history_lines, entries, markdown_images| {
                    history_lines.visible_image_placements(
                        entries,
                        settings,
                        transcript_start,
                        transcript_count,
                        &|entry_index, sources| {
                            markdown_images.ready_images(entry_index, sources, &cwd)
                        },
                    )
                });
        placements.iter_mut().for_each(|placement| {
            placement.row = placement.row.saturating_add(visible_header_lines);
        });
        placements
    }

    pub(super) fn render_feed_images(
        &self,
        frame: &mut Frame<'_>,
        history_area: Rect,
        visible_images: &[VisibleImagePlacement],
    ) {
        for placement in visible_images {
            let image_y = history_area.y.saturating_add(placement.row as u16);
            let available_height = history_area.bottom().saturating_sub(image_y);
            let visible_height = (placement.height as u16).min(available_height);
            if visible_height == 0 {
                continue;
            }
            let columns = &placement.columns;
            let image_area = Rect::new(
                history_area.x.saturating_add(columns.start as u16),
                image_y,
                columns.len() as u16,
                visible_height,
            )
            .intersection(history_area);
            placement.image.render_partial(
                frame,
                image_area,
                placement.total_height,
                placement.skip_rows,
            );
        }
    }
}

/// Uses conservative environment hints without probing stdin. Persistent tmux
/// sessions are kept on the text fallback because terminal-specific variables
/// can describe a previous client rather than the active attachment.
///
/// Under Herdr, Ghostty/Kitty variables describe the outer host terminal.
/// Herdr renders standard Kitty graphics from pane PTYs natively and reports
/// pixel sizes through the pane winsize, so it takes the same path.
///
/// Kitty graphics name the picture in a cell's color, which `NO_COLOR` leaves
/// out, so there are none under it.
pub(super) fn picker_from_environment() -> Option<Picker> {
    if Colored::ansi_color_disabled_memoized() {
        return None;
    }
    let in_tmux = std::env::var_os("TMUX").is_some()
        || std::env::var("TERM_PROGRAM").is_ok_and(|value| value.eq_ignore_ascii_case("tmux"));
    let host_supports_kitty = kitty_graphics_environment(
        in_tmux,
        std::env::var_os("KITTY_WINDOW_ID").is_some(),
        std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some(),
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var("TERM").ok().as_deref(),
    );
    host_supports_kitty
        .then(|| kitty_picker(font_size_from_winsize().unwrap_or(FALLBACK_KITTY_FONT)))
}

/// `Picker::halfblocks()` default. Used for native Kitty when the terminal
/// does not report pixel window size, instead of smuggling the guess out of
/// a halfblocks constructor.
const FALLBACK_KITTY_FONT: FontSize = FontSize::new(10, 20);

fn kitty_picker(font: FontSize) -> Picker {
    // `from_fontsize` is deprecated in favor of `from_query_stdio`, but the
    // stdio query needs raw mode. It is the only constructor that accepts
    // externally known cell metrics.
    #[allow(deprecated)]
    let mut picker = Picker::from_fontsize(font);
    picker.set_protocol_type(ProtocolType::Kitty);
    picker
}

/// Cell pixel size from the controlling terminal's window size, when the
/// terminal fills in pixel dimensions. Without this, Kitty placements use
/// [`FALLBACK_KITTY_FONT`] and can reserve rows the bitmap never fills.
#[cfg(unix)]
fn font_size_from_winsize() -> Option<FontSize> {
    use std::os::fd::AsRawFd as _;
    let mut winsize = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCGWINSZ writes into a valid, properly sized `winsize`.
    let status = unsafe {
        libc::ioctl(
            std::io::stdout().as_raw_fd(),
            libc::TIOCGWINSZ,
            &mut winsize as *mut libc::winsize,
        )
    };
    if status != 0 {
        return None;
    }
    cell_font_size(
        winsize.ws_xpixel,
        winsize.ws_ypixel,
        winsize.ws_col,
        winsize.ws_row,
    )
}

#[cfg(not(unix))]
fn font_size_from_winsize() -> Option<FontSize> {
    None
}

/// Converts window pixels and cell counts to a font size. Rejects a zero
/// quotient so `Resize::Fit` cannot treat height 0 as `u16::MAX` reserved rows.
#[cfg(any(unix, test))]
pub(super) fn cell_font_size(xpixel: u16, ypixel: u16, cols: u16, rows: u16) -> Option<FontSize> {
    if xpixel == 0 || ypixel == 0 || cols == 0 || rows == 0 {
        return None;
    }
    let width = xpixel / cols;
    let height = ypixel / rows;
    (width > 0 && height > 0).then_some(FontSize::new(width, height))
}

fn kitty_graphics_environment(
    in_tmux: bool,
    has_kitty_window_id: bool,
    has_ghostty_resources: bool,
    term_program: Option<&str>,
    term: Option<&str>,
) -> bool {
    !in_tmux
        && (has_kitty_window_id
            || has_ghostty_resources
            || term_program.is_some_and(|program| {
                matches!(program.to_ascii_lowercase().as_str(), "kitty" | "ghostty")
            })
            || term.is_some_and(|term| {
                let term = term.to_ascii_lowercase();
                term.contains("kitty") || term.contains("ghostty")
            }))
}

#[cfg(test)]
#[path = "feed_image_tests.rs"]
mod tests;
