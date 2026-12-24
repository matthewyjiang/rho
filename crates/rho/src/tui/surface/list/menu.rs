//! What an `Items` can be narrowed by, as one list to pick from.

use rho_a2ui::{Items, Standing};

/// The filters of a list, how they stand first.
#[derive(Clone, Debug, Default)]
pub(in crate::tui::surface) struct Menu {
    pub(in crate::tui::surface) lines: Vec<MenuLine>,
    /// The line the person is on, a [`MenuLine::Pick`] if there is one.
    pub(in crate::tui::surface) at: usize,
}

#[derive(Clone, Debug)]
pub(in crate::tui::surface) enum MenuLine {
    Title(String),
    Pick {
        name: String,
        count: usize,
        picked: bool,
        /// One of its kind at a time.
        single: bool,
        by: Pick,
    },
}

#[derive(Clone, Debug)]
pub(in crate::tui::surface) enum Pick {
    Standing(Standing),
    Value(usize, Option<String>),
}

impl Menu {
    pub(super) fn of(items: &Items, at: usize) -> Self {
        let mut lines = Vec::new();
        let mut counts = items.counts();
        // One picked stays on offer, or it couldn't be put back.
        if let Some(only) = items.only() {
            if !counts.iter().any(|(standing, _)| *standing == only) {
                counts.push((only, 0));
                counts.sort_unstable();
            }
        }
        if !counts.is_empty() {
            lines.push(MenuLine::Title("State".to_owned()));
        }
        lines.extend(counts.into_iter().map(|(standing, count)| MenuLine::Pick {
            name: standing.label().to_owned(),
            count,
            picked: items.only() == Some(standing),
            single: true,
            by: Pick::Standing(standing),
        }));
        for (filter, label) in items.filters().enumerate() {
            lines.push(MenuLine::Title(label.to_owned()));
            let offers = items.offers(filter).into_iter();
            lines.extend(offers.map(|offer| MenuLine::Pick {
                name: offer.name,
                count: offer.count,
                picked: offer.picked,
                single: false,
                by: Pick::Value(filter, offer.value),
            }));
        }
        let mut menu = Self { lines, at };
        menu.at = menu.pick_from(at.min(menu.lines.len()), /*forward*/ true);
        menu
    }

    /// The nearest line to pick, from `at` on.
    fn pick_from(&self, at: usize, forward: bool) -> usize {
        let is_pick = |at: &usize| matches!(self.lines.get(*at), Some(MenuLine::Pick { .. }));
        let below = || (at..self.lines.len()).find(is_pick);
        let above = || (0..=at).rev().find(is_pick);
        let found = if forward {
            below().or_else(above)
        } else {
            above().or_else(below)
        };
        found.unwrap_or(0)
    }

    /// The line `by` lines away.
    pub(super) fn moved(&self, by: isize) -> usize {
        let last = self.lines.len().saturating_sub(1);
        self.pick_from(self.at.saturating_add_signed(by).min(last), by > 0)
    }

    pub(super) fn picked(&self) -> Option<Pick> {
        match self.lines.get(self.at)? {
            MenuLine::Pick { by, .. } => Some(by.clone()),
            MenuLine::Title(_) => None,
        }
    }
}
