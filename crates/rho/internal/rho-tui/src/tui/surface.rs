//! A2UI surfaces in the transcript: what the session's `ui` calls showed,
//! drawn under each call's card and operated from the keyboard.
//!
//! [`store::SurfaceStore`] holds the session's A2UI processor, which every
//! `ui` call's messages go through once. [`tree`] reads one surface out of
//! it as a typed [`tree::SurfaceTree`]: what to draw, and the controls the
//! keyboard reaches, in order. [`render`] turns a tree into transcript
//! lines, and [`focus`] is where the keyboard is. [`reconcile`] tells which
//! of the reader's choices still belong to the same control after an update,
//! and [`unsent`] keeps what the user entered until it is sent. [`pictures`]
//! reads the files that open `Image`s name and keeps them. [`search`] is the
//! search the terminal adds to a long list.
//! A [`SurfaceEntry`] holds a snapshot of its surface, so drawing the
//! transcript stays a function of its entries; `app` takes a new snapshot
//! after every change.

use rho_sdk::ToolCallId;

mod app;
mod focus;
mod pictures;
mod reconcile;
mod render;
mod search;
mod store;
mod tree;
mod unsent;
mod waiting;

pub(super) use focus::SurfaceFocus;
use pictures::{ShownPictures, SurfacePictures};
pub(super) use render::{layout_with_frame, surface_layout, Block, MAX_WIDTH};
use store::SurfaceStore;
use tree::SurfaceTree;

/// Center the whole surface, including short hint lines, in the transcript.
pub(super) fn leading_gutter(inner_width: usize) -> usize {
    super::render::TRANSCRIPT_LEADING_GUTTER + inner_width.saturating_sub(render::MAX_WIDTH) / 2
}

/// A surface in the transcript, under the card of the call that showed it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SurfaceEntry {
    /// The `ui` call it is drawn under.
    pub(in crate::tui) call: ToolCallId,
    /// The surface's id, unique within the session.
    pub(in crate::tui) surface: String,
    /// What to draw. `None` draws nothing: the surface was deleted, or a
    /// later call showed it again and it is drawn under that call's card.
    pub(in crate::tui) view: Option<SurfaceView>,
}

/// One surface as it stands, and where the keyboard is on it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SurfaceView {
    /// Stays true for this call even after the turn releases the button locks.
    pub(in crate::tui) answered: bool,
    tree: std::sync::Arc<SurfaceTree>,
    /// What the reader's searches leave of each of the tree's lists.
    searches: Vec<search::Shown>,
    keyboard: Keyboard,
    /// The pictures it draws. `None` where lines stand for all of them.
    pictures: Option<Box<ShownPictures>>,
    /// Boxed, since every transcript entry has room for a view.
    stands_for: Box<StandsFor>,
}

/// The data behind the focused control, to notice when an update puts
/// another item in its place.
#[derive(Clone, Debug, Default, PartialEq)]
struct StandsFor {
    /// The list its template repeats for.
    list: Option<serde_json::Value>,
    /// What pressing it would send.
    context: Option<serde_json::Value>,
}

/// What the keyboard does to a surface, as its view shows it.
#[derive(Clone, Debug, PartialEq)]
enum Keyboard {
    /// Elsewhere. `reachable` when the focus chord moves it here.
    Away { reachable: bool },
    /// On control `index` of the tree's focusables.
    On {
        index: usize,
        editing: Option<Editing>,
    },
}

/// The text being typed into the focused field.
#[derive(Clone, Debug, PartialEq)]
struct Editing {
    text: String,
    /// The caret, in characters from the start.
    cursor: usize,
    /// Why `text` is not the field's value yet.
    invalid: Option<&'static str>,
}

/// The followed session's surfaces, and where the keyboard is on them.
#[derive(Default)]
pub(super) struct Surfaces {
    session: Option<String>,
    store: SurfaceStore,
    /// Surfaces of calls still in the live tool batch, drawn under their
    /// live cards. A call that closes takes its surface to the transcript.
    live: Vec<SurfaceEntry>,
    focus: SurfaceFocus,
    pub(super) waiting: Option<u32>,
    destinations: Vec<waiting::Destination>,
    /// The latest surface with a control, as of the last sync.
    latest: Option<waiting::Destination>,
    pictures: SurfacePictures,
    /// Reveal the new stop once, without fighting subsequent manual scrolling.
    reveal: bool,
}

impl SurfaceView {
    /// Whether it draws a picture, or keeps room for one.
    pub(super) fn has_pictures(&self) -> bool {
        self.pictures.is_some()
    }
}

impl Surfaces {
    pub(super) fn reads_pictures(&self) -> bool {
        self.pictures.has_pending()
    }

    /// Surfaces follow live tool cards, even in zen mode where the cards
    /// themselves are hidden. Their focus rows are relative to the feed.
    pub(super) fn append_live(
        &self,
        live: &mut super::live_history::LiveHistory,
        width: usize,
        max_image_height: u16,
        layout: impl Fn(&SurfaceView, usize, u16) -> Block,
    ) {
        use super::render::styled_blank_line;
        let lines = &mut live.lines;
        for entry in &self.live {
            let Some(view) = entry.view.as_ref() else {
                continue;
            };
            let block = layout(view, width, max_image_height);
            if let Some(range) = block.focus {
                live.surface_focus = Some(lines.len() + range.start..lines.len() + range.end);
            }
            let top = lines.len();
            live.surfaces
                .insert(entry.surface.clone(), top..top + block.lines.len());
            live.decoration_rows
                .extend(block.decoration_rows.iter().map(|row| top + row));
            live.pictures.extend(
                block
                    .pictures
                    .into_iter()
                    .map(|picture| picture.moved(top, /*columns*/ 0)),
            );
            lines.extend(block.lines);
            lines.push(styled_blank_line(width, ratatui::style::Style::default()));
        }
    }

    /// `surface` as it is drawn: under its live card, or in `entries`, the
    /// transcript.
    fn view<'a>(&'a self, entries: &'a [super::Entry], surface: &str) -> Option<&'a SurfaceView> {
        let settled = entries.iter().rev().filter_map(|entry| match entry {
            super::Entry::Surface(shown) => Some(shown),
            _ => None,
        });
        self.live
            .iter()
            .chain(settled)
            .filter(|entry| entry.surface == surface)
            .find_map(|entry| entry.view.as_ref())
    }

    /// Whether the keyboard is on a surface, not the composer.
    pub(super) fn has_keyboard(&self) -> bool {
        self.focus.place().is_some()
    }

    /// The index in `entries`, the transcript, of the surface the keyboard
    /// is on. `None` while it is elsewhere or on a live call's surface.
    pub(super) fn operated_entry(&self, entries: &[super::Entry]) -> Option<usize> {
        let (surface, _) = self.focus.place()?;
        entries.iter().rposition(|entry| {
            matches!(entry, super::Entry::Surface(shown)
                if shown.surface == surface && shown.view.is_some())
        })
    }
}

impl super::App {
    pub(super) fn reveal_surface_focus(
        &mut self,
        live: &super::live_history::LiveHistory,
        history_len: usize,
        height: usize,
        settings: super::history_cache::HistoryRenderSettings,
    ) {
        if !std::mem::take(&mut self.surfaces.reveal) {
            return;
        }
        let (top, focus) = if let Some(range) = &live.surface_focus {
            (history_len - live.lines.len(), range.clone())
        } else {
            let Some(index) = self.surfaces.operated_entry(self.history.entries()) else {
                return;
            };
            let Some(rows) = self.history.lines().entry_line_range(index) else {
                return;
            };
            let Some(super::Entry::Surface(SurfaceEntry {
                view: Some(view), ..
            })) = self.history.get(index)
            else {
                return;
            };
            let layout = surface_layout(
                view,
                super::render::padded_content_width(settings.width),
                settings.max_image_height,
            );
            let Some(focus) = layout.focus else { return };
            (
                self.visible_session_header_len(settings.width) + rows.start,
                focus,
            )
        };
        // Move just far enough to show the opened part, never past its title.
        let current = self
            .history
            .scroll_chrome()
            .visible_start(history_len, height);
        let start = current
            .max((top + focus.end).saturating_sub(height))
            .min(top + focus.start);
        self.history
            .scroll_chrome_mut()
            .hold_top_line(history_len, height, start);
    }
}
