//! Shared overflow and pointer machine for stacked activity rails.
//!
//! The rail has no clock. A finished row stays exactly while its host keeps
//! serving it, and hosts stop serving it when its result is delivered, so the
//! row leaves in the same repaint that lands the result in the transcript.

use ratatui::layout::{Position, Rect};

use super::activity::{self, RailRowState};

pub(super) trait RailItem {
    fn id(&self) -> &str;
    fn is_live(&self) -> bool;
    fn is_failure(&self) -> bool;
    /// Whether the row gives way while the rail's other rows fill every
    /// slot, as a row that only summarizes others does.
    fn yields(&self) -> bool {
        false
    }
}

/// What a pointer hit on a capped rail means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RailHit {
    Item(String),
    Overflow,
}

/// Whether the overflow row accepts hover, press, and activate, as every
/// row it does not hide does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RailPointerPolicy {
    /// The overflow row only summarizes what it hides.
    OverflowDisplayOnly,
    /// The overflow row activates as `overflow_id`.
    OverflowOpens { overflow_id: &'static str },
}

#[derive(Clone, Debug)]
pub(super) struct StackedRail<T> {
    items: Vec<T>,
    hovered_id: Option<String>,
    pressed_id: Option<String>,
    pointer: RailPointerPolicy,
}

impl<T> StackedRail<T> {
    pub(super) fn new(pointer: RailPointerPolicy) -> Self {
        Self {
            items: Vec::new(),
            hovered_id: None,
            pressed_id: None,
            pointer,
        }
    }

    pub(super) fn items(&self) -> &[T] {
        &self.items
    }

    pub(super) fn is_active(&self) -> bool {
        !self.items.is_empty()
    }

    pub(super) fn desired_height(&self) -> usize {
        self.items.len().min(activity::MAX_VISIBLE_RAIL_ROWS)
    }

    pub(super) fn clear_pointer_state(&mut self) {
        self.hovered_id = None;
        self.pressed_id = None;
    }

    pub(super) fn clear_pressed(&mut self) {
        self.pressed_id = None;
    }

    pub(super) fn pressed_id(&self) -> Option<&str> {
        self.pressed_id.as_deref()
    }

    /// Returns whether the hovered id changed.
    pub(super) fn set_hovered(&mut self, id: Option<&str>) -> bool {
        if self.hovered_id.as_deref() == id {
            return false;
        }
        self.hovered_id = id.map(str::to_owned);
        true
    }

    /// Returns whether the pressed id changed.
    pub(super) fn set_pressed(&mut self, id: Option<&str>) -> bool {
        if self.pressed_id.as_deref() == id {
            return false;
        }
        self.pressed_id = id.map(str::to_owned);
        true
    }
}

impl<T: RailItem + PartialEq> StackedRail<T> {
    /// Replace the rows with the host's current snapshot. Returns whether
    /// anything changed.
    pub(super) fn ingest(&mut self, items: Vec<T>) -> bool {
        if self.items == items {
            return false;
        }
        self.items = items;
        if !self
            .hovered_id
            .as_deref()
            .is_some_and(|id| self.pointer_active(id))
        {
            self.hovered_id = None;
        }
        if !self
            .pressed_id
            .as_deref()
            .is_some_and(|id| self.pointer_active(id))
        {
            self.pressed_id = None;
        }
        true
    }

    fn pointer_active(&self, id: &str) -> bool {
        let overflow = match self.pointer {
            RailPointerPolicy::OverflowDisplayOnly => false,
            RailPointerPolicy::OverflowOpens { overflow_id } => {
                id == overflow_id && self.overflow_active()
            }
        };
        overflow || self.items.iter().any(|item| item.id() == id)
    }

    fn overflow_active(&self) -> bool {
        self.listed(activity::MAX_VISIBLE_RAIL_ROWS).len() > activity::MAX_VISIBLE_RAIL_ROWS
    }
}

impl<T: RailItem> StackedRail<T> {
    /// The rows that compete for `cap` slots: every row, unless the rows
    /// that do not yield fill them, when those that do give way.
    fn listed(&self, cap: usize) -> Vec<&T> {
        let others = self.items.iter().filter(|item| !item.yields()).count();
        self.items
            .iter()
            .filter(|item| others < cap || !item.yields())
            .collect()
    }

    pub(super) fn live_count(&self) -> usize {
        self.items.iter().filter(|item| item.is_live()).count()
    }

    pub(super) fn live_items(&self) -> impl Iterator<Item = &T> {
        self.items.iter().filter(|item| item.is_live())
    }

    pub(super) fn highlighted_row(&self, height: usize) -> Option<(usize, RailRowState)> {
        let (rows, hidden) = self.visible(height);
        let row_for = |id: &str| {
            rows.iter()
                .position(|item| item.id() == id)
                .or_else(|| match (hidden, self.pointer) {
                    (Some(_), RailPointerPolicy::OverflowOpens { overflow_id })
                        if id == overflow_id =>
                    {
                        Some(rows.len())
                    }
                    _ => None,
                })
        };
        if let Some(row) = self.pressed_id.as_deref().and_then(row_for) {
            return Some((row, RailRowState::Pressed));
        }
        self.hovered_id
            .as_deref()
            .and_then(row_for)
            .map(|row| (row, RailRowState::Hovered))
    }

    pub(super) fn hit_at(&self, area: Rect, column: u16, row: u16) -> Option<RailHit> {
        if !area.contains(Position { x: column, y: row }) || area.height == 0 {
            return None;
        }
        let index = row.saturating_sub(area.y) as usize;
        let (rows, hidden) = self.visible(area.height as usize);
        if index < rows.len() {
            return Some(RailHit::Item(rows[index].id().to_owned()));
        }
        if hidden.is_some() && index == rows.len() {
            return match self.pointer {
                RailPointerPolicy::OverflowOpens { .. } => Some(RailHit::Overflow),
                RailPointerPolicy::OverflowDisplayOnly => None,
            };
        }
        None
    }

    pub(super) fn visible(&self, height: usize) -> (Vec<&T>, Option<usize>) {
        let listed = self.listed(activity::MAX_VISIBLE_RAIL_ROWS.min(height));
        let (indices, hidden) = activity::select_capped_rail_rows(
            &listed,
            height,
            |item| item.is_live(),
            |item| item.is_failure(),
        );
        (
            indices.into_iter().map(|index| listed[index]).collect(),
            hidden,
        )
    }

    pub(super) fn row_state(&self, id: &str) -> RailRowState {
        if self.pressed_id.as_deref() == Some(id) {
            RailRowState::Pressed
        } else if self.hovered_id.as_deref() == Some(id) {
            RailRowState::Hovered
        } else {
            RailRowState::Idle
        }
    }

    pub(super) fn overflow_row_state(&self) -> RailRowState {
        match self.pointer {
            RailPointerPolicy::OverflowOpens { overflow_id } => self.row_state(overflow_id),
            RailPointerPolicy::OverflowDisplayOnly => RailRowState::Idle,
        }
    }
}
