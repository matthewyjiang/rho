//! One row space: the header, measured entries and the live tail. Only the
//! measured entries have cached links, copy buttons and image placements.

use std::path::Path;

use ratatui::text::Line;

use super::Conversation;
use crate::tui::{
    feed_image::VisibleImagePlacement,
    first_run::{HeaderHints, SetupState},
    history_cache::{
        EntryImageResolver, HistoryLineCache, HistoryLineSlice, HistoryRenderSettings,
    },
    session_header_lines,
    text_links::RowLink,
    CodeBlockCopyTarget, Entry, Theme,
};

pub(in crate::tui) struct Header<'a> {
    pub(in crate::tui) talk: Option<&'a rho_bot::SavedTalk>,
    pub(in crate::tui) notice: Option<&'a str>,
    pub(in crate::tui) setup: SetupState,
    pub(in crate::tui) hints: HeaderHints,
}

pub(super) struct CachedHeader {
    talk: Option<rho_bot::SavedTalk>,
    notice: Option<String>,
    setup: SetupState,
    hints: HeaderHints,
    width: usize,
    theme: u64,
    lines: Vec<Line<'static>>,
}

pub(in crate::tui) struct Rows<'a> {
    pub(in crate::tui) header: &'a [Line<'static>],
    cache: &'a mut HistoryLineCache,
    entries: &'a [Entry],
    settings: HistoryRenderSettings,
    images: &'a crate::tui::markdown_image::MarkdownImageCache,
    cwd: &'a Path,
}

impl Header<'_> {
    fn lines(self, cache: &mut Option<CachedHeader>, width: usize) -> &[Line<'static>] {
        let Header {
            talk,
            notice,
            setup,
            hints,
        } = self;
        let theme = Theme::generation();
        if cache.as_ref().is_none_or(|h| {
            h.width != width
                || h.theme != theme
                || h.talk.as_ref() != talk
                || h.notice.as_deref() != notice
                || h.setup != setup
                || h.hints != hints
        }) {
            *cache = Some(CachedHeader {
                talk: talk.cloned(),
                notice: notice.map(str::to_owned),
                setup,
                width,
                theme,
                lines: session_header_lines(
                    talk.map(crate::tui::bot_talk::title),
                    notice,
                    setup,
                    &hints,
                    width,
                ),
                hints,
            });
        }
        &cache.as_ref().expect("header populated above").lines
    }
}

impl Conversation {
    /// The intro joins the document only once the entire prefix is measured.
    pub(in crate::tui) fn header_lines(
        &mut self,
        header: Option<Header<'_>>,
        width: usize,
    ) -> &[Line<'static>] {
        header
            .filter(|_| !self.has_unmeasured_prefix())
            .map(|header| header.lines(&mut self.header, width))
            .unwrap_or_default()
    }

    pub(in crate::tui) fn rows<'a>(
        &'a mut self,
        settings: HistoryRenderSettings,
        cwd: &'a Path,
        header: Option<Header<'_>>,
    ) -> Rows<'a> {
        self.lines
            .set_open_stream_tail(self.open_stream_tail(settings.shows_work()));
        Rows {
            header: header
                .filter(|_| !self.has_unmeasured_prefix())
                .map(|header| header.lines(&mut self.header, settings.width))
                .unwrap_or_default(),
            cache: &mut self.lines,
            entries: &self.transcript,
            settings,
            images: &self.images,
            cwd,
        }
    }

    pub(in crate::tui) fn grow_prefix(
        &mut self,
        settings: HistoryRenderSettings,
        cwd: &Path,
        enough: impl Fn(&HistoryLineCache, usize) -> bool,
    ) -> usize {
        self.lines.grow_prefix(
            &self.transcript,
            settings,
            &|i, sources| self.images.ready_images(i, sources, cwd),
            enough,
        )
    }
}

impl Rows<'_> {
    fn query<'a, R>(
        &'a mut self,
        read: impl FnOnce(
            &'a mut HistoryLineCache,
            &[Entry],
            HistoryRenderSettings,
            EntryImageResolver<'_>,
        ) -> R,
    ) -> R {
        read(self.cache, self.entries, self.settings, &|i, sources| {
            self.images.ready_images(i, sources, self.cwd)
        })
    }

    pub(in crate::tui) fn committed_len(&mut self) -> usize {
        self.header
            .len()
            .saturating_add(self.query(HistoryLineCache::line_count))
    }

    pub(in crate::tui) fn measured(&mut self) -> impl Iterator<Item = &Line<'static>> {
        let header = self.header;
        header
            .iter()
            .chain(self.query(HistoryLineCache::measured_lines))
    }

    fn split(&self, slice: HistoryLineSlice) -> (usize, HistoryLineSlice) {
        let above = self
            .header
            .len()
            .saturating_sub(slice.start)
            .min(slice.count);
        (
            above,
            HistoryLineSlice {
                start: slice.start.saturating_sub(self.header.len()),
                count: slice.count - above,
            },
        )
    }

    pub(in crate::tui) fn visible(
        &mut self,
        slice: HistoryLineSlice,
        live: &[Line<'static>],
    ) -> Vec<Line<'static>> {
        let (above, entries) = self.split(slice);
        let mut lines = self
            .header
            .iter()
            .skip(slice.start)
            .take(above)
            .cloned()
            .collect::<Vec<_>>();
        self.query(|cache, data, settings, images| {
            cache.extend_visible_lines(data, settings, entries, &mut lines, images)
        });
        if lines.len() < slice.count && !live.is_empty() {
            let start = slice.start.saturating_sub(self.committed_len());
            lines.extend(
                live.iter()
                    .skip(start)
                    .take(slice.count - lines.len())
                    .cloned(),
            );
        }
        lines
    }

    pub(in crate::tui) fn links(&mut self, slice: HistoryLineSlice) -> Vec<RowLink> {
        let (above, entries) = self.split(slice);
        self.query(|cache, data, settings, images| {
            cache.visible_links(data, settings, entries, images)
        })
        .into_iter()
        .map(|link| link.shifted(above, 0))
        .collect()
    }

    pub(in crate::tui) fn pictures(
        &mut self,
        slice: HistoryLineSlice,
    ) -> Vec<VisibleImagePlacement> {
        let (above, entries) = self.split(slice);
        let mut visible = self.query(|cache, data, settings, images| {
            cache.visible_image_placements(data, settings, entries.start, entries.count, images)
        });
        for picture in &mut visible {
            picture.row += above;
        }
        visible
    }

    pub(in crate::tui) fn copy_target(&mut self, line: usize) -> Option<CodeBlockCopyTarget> {
        let index = line.checked_sub(self.header.len())?;
        let block = self.query(|cache, data, settings, images| {
            cache.code_block_at_line(data, settings, index, images)
        })?;
        Some(CodeBlockCopyTarget {
            line,
            columns: block.copy_columns,
            text: block.text,
        })
    }
}
