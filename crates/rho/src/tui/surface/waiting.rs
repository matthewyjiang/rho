//! Alt+U follows the same marked parts as the session job, including ones
//! the reader hasn't opened. The job reports a count, not which of the
//! parts another client answered, so a partial count never trims this list.

use std::collections::HashSet;

use rho_a2ui::Resolved;

use super::{
    tree::{Properties, Target},
    SurfaceFocus, Surfaces,
};
use crate::{
    tools::ui::walk_surface_parts,
    tui::{
        frame_context::FrameContext, line_editor::LineEditor, render::padded_content_width, App,
        Entry, Theme,
    },
};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
};

#[derive(Clone)]
pub(super) struct Destination {
    surface: String,
    // Without a marked part, a surface starts at its first control.
    path: Vec<Target>,
}

impl Destination {
    pub(super) fn first_control(surface: String) -> Self {
        Self {
            surface,
            path: Vec::new(),
        }
    }
}

impl Surfaces {
    pub(super) fn update_destinations(&mut self, surface: &str, live: bool) {
        self.destinations.retain(|item| item.surface != surface);
        let mut path = Vec::new();
        let mut seen = HashSet::new();
        walk_surface_parts(
            &self.store.processor,
            surface,
            |depth, id, scope, marked| {
                path.truncate(depth);
                let target = Target {
                    component: id.to_owned(),
                    scope: scope.clone(),
                };
                path.push(target.clone());
                if marked.is_some() && seen.insert(target) {
                    self.destinations.push(Destination {
                        surface: surface.to_owned(),
                        path: path.clone(),
                    });
                }
            },
        );
        if seen.is_empty() && live && self.store.drawn_under(surface).is_some() {
            self.destinations
                .push(Destination::first_control(surface.to_owned()));
        }
    }

    pub(super) fn retain_live_calls(&mut self) {
        self.destinations.retain(|item| {
            !item.path.is_empty() || self.live.iter().any(|entry| entry.surface == item.surface)
        });
    }

    /// Where `Alt+U` goes from here, in order, while something waits: every
    /// waiting part, then the latest surface if it has none, which no other
    /// key reaches.
    fn stops_from_here(&self, entries: &[Entry]) -> Vec<&Destination> {
        if self.waiting == Some(0) || self.destinations.is_empty() {
            return Vec::new();
        }
        let latest = self.latest.iter().filter(|latest| {
            let mut waiting = self.destinations.iter();
            waiting.all(|item| item.surface != latest.surface)
        });
        let mut stops: Vec<&Destination> = self.destinations.iter().chain(latest).collect();
        let current = self.focus.place().and_then(|(surface, index)| {
            let tree = &self.view(entries, surface)?.tree;
            tree.focusables
                .get(..=index)?
                .iter()
                .rev()
                .find_map(|stop| {
                    stops.iter().position(|item| {
                        item.surface == surface
                            && item.path.last().is_none_or(|target| *target == stop.target)
                    })
                })
        });
        let start = match (current, self.focus.place()) {
            (Some(current), _) => current + 1,
            // No part of this surface comes before the keyboard.
            (None, Some((surface, _))) => stops
                .iter()
                .position(|item| item.surface == surface)
                .unwrap_or(0),
            (None, None) => 0,
        };
        let count = stops.len();
        stops.rotate_left(start % count);
        stops
    }

    fn reveal(&mut self, destination: &Destination) -> Option<usize> {
        let surface = &destination.surface;
        let local = self.store.local.get_mut(surface)?;
        for (i, target) in destination.path.iter().enumerate() {
            let component =
                self.store
                    .processor
                    .resolve(surface, &target.component, &target.scope)?;
            match component.kind.as_str() {
                "Collapsible" => {
                    local.sections.insert(target.clone(), /*open*/ true);
                }
                "Modal" => {
                    local.selections.insert(target.clone(), /*open*/ 1);
                }
                "Tabs" => {
                    let next = destination.path.get(i + 1)?;
                    let Resolved::List(tabs) = component.properties.get("tabs")? else {
                        return None;
                    };
                    let selected = tabs.iter().position(|tab| {
                        let Resolved::Object(tab) = tab else {
                            return false;
                        };
                        Properties(tab).child("child").is_some_and(|child| {
                            child.id == next.component && child.scope == next.scope
                        })
                    })?;
                    local.selections.insert(target.clone(), selected);
                }
                _ => {}
            }
        }
        let tree = self.store.tree(surface)?;
        let index = tree.focusables.iter().position(|stop| {
            destination
                .path
                .last()
                .is_none_or(|target| *target == stop.target)
        })?;
        for (list, shown) in tree.lists.iter().zip(self.store.searches(surface, &tree)) {
            if list
                .row_of(index)
                .is_some_and(|row| !shown.rows.contains(&row))
            {
                let search = &tree.focusables[list.focus].target;
                self.store
                    .edit_search(surface, search, |editor| *editor = LineEditor::new(""));
            }
        }
        self.store.follow_keyboard(surface, &tree, index);
        Some(index)
    }
}

impl App {
    pub(in crate::tui) fn surface_hint(&self, ctx: &FrameContext) -> Option<(Rect, Line<'static>)> {
        let stops = self.surfaces.stops_from_here(self.history.entries());
        let next = *stops.first()?;
        let area = ctx.layout.history_content;
        let start = self.visible_history_start(ctx.history_len, usize::from(area.height));
        let visible = start..start + usize::from(area.height);
        let mut arrow = "↑";
        let entries = self
            .history
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let Entry::Surface(entry) = entry else {
                    return None;
                };
                let view = entry.view.as_ref()?;
                let rows = self.history.lines().entry_line_range(index)?;
                Some((
                    entry,
                    view,
                    ctx.header_len + rows.start..ctx.header_len + rows.end,
                ))
            });
        let live = self.surfaces.live.iter().filter_map(|entry| {
            let view = entry.view.as_ref()?;
            let rows = ctx.live_history.surfaces.get(&entry.surface)?;
            let top = ctx.history_len - ctx.live_history.lines.len();
            Some((entry, view, top + rows.start..top + rows.end))
        });
        for (entry, view, rows) in entries.chain(live) {
            if entry.surface == next.surface && rows.start >= visible.end {
                arrow = "↓";
            }
            let mut parts = self
                .surfaces
                .destinations
                .iter()
                .filter(|part| part.surface == entry.surface)
                .peekable();
            let Some(first) = parts.peek() else { continue };
            if rows.start >= visible.end || rows.end <= visible.start {
                continue;
            }
            if first.path.is_empty() {
                return None;
            }
            let block = super::surface_layout(
                view,
                padded_content_width(ctx.width),
                ctx.settings.max_image_height,
            );
            for (stop, section) in block.sections {
                let target = &view.tree.focusables[stop].target;
                let row = rows.start + section.start;
                if row < visible.end
                    && rows.start + section.end > visible.start
                    && parts.clone().any(|item| item.path.last() == Some(target))
                {
                    return None;
                }
                if entry.surface == next.surface && next.path.contains(target) && row >= visible.end
                {
                    arrow = "↓";
                }
            }
        }
        let count = self
            .surfaces
            .waiting
            .map_or(self.surfaces.destinations.len(), |n| n as usize);
        let label = if count == 1 {
            "Needs you".to_owned()
        } else {
            format!("{count} need you")
        };
        let line = Line::from(vec![
            Span::styled(
                format!("{arrow} {label} · "),
                Theme::jump_to_bottom_attention(),
            ),
            Span::styled("Alt+U", Theme::jump_to_bottom_shortcut()),
        ]);
        let width = line.width() as u16;
        let mut y = area.bottom().checked_sub(1)?;
        // Scrolled up during a turn, the last row is the activity line's.
        if ctx.layout.activity_rail.is_some_and(|rail| rail.y == y) {
            y = y.checked_sub(1)?;
        }
        let right = ctx
            .layout
            .jump_to_bottom
            .filter(|jump| jump.y == y)
            .map_or(area.right(), |jump| jump.x.saturating_sub(1));
        (right >= area.x + width && y >= area.y)
            .then(|| (Rect::new(right - width, y, width, 1), line))
    }

    /// Moves the keyboard to the next stop, if anything waits. One in a list
    /// the user has since shortened is passed over.
    pub(super) fn focus_next_waiting(&mut self) -> bool {
        let stops = self.surfaces.stops_from_here(self.history.entries());
        let stops: Vec<Destination> = stops.into_iter().cloned().collect();
        if stops.is_empty() {
            return false;
        }
        self.leave_surface();
        let Some((destination, index)) = stops.into_iter().find_map(|destination| {
            let index = self.surfaces.reveal(&destination)?;
            Some((destination, index))
        }) else {
            return false;
        };
        // Reconcile the newly opened tree before assigning an index into it.
        self.sync_surfaces();
        self.surfaces.focus = SurfaceFocus::Navigating {
            surface: destination.surface,
            index,
        };
        self.sync_surfaces();
        true
    }
}
