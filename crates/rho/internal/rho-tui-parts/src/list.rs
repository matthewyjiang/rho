//! Variable-height lists. Measure when the rows change, build only visible
//! items at paint time. A detail can expand below one item without reindexing.
use std::ops::Range;

use ratatui::{
    layout::{Position, Rect},
    text::Line,
    widgets::Paragraph,
    Frame,
};

use crate::{Action, Hits, RowFill};

#[derive(Default, Debug)]
pub struct Scroll {
    top: usize,
    detached: bool,
    /// The last frame's height.
    page: usize,
}

impl Scroll {
    pub fn by(&mut self, lines: isize) {
        self.top = self.top.saturating_add_signed(lines);
        self.detached = true;
    }

    pub fn page(&mut self, pages: isize) {
        self.by(pages * self.page.max(1) as isize);
    }

    pub fn follow(&mut self) {
        self.detached = false;
    }

    pub fn visible(
        &mut self,
        total: usize,
        height: usize,
        reveal: Option<Range<usize>>,
    ) -> Range<usize> {
        self.page = height;
        if let Some(rows) = reveal.filter(|_| !self.detached) {
            self.top = self
                .top
                .max(rows.end.saturating_sub(height))
                .min(rows.start);
        }
        self.top = self.top.min(total.saturating_sub(height));
        self.top..total.min(self.top + height)
    }
}

#[derive(Default)]
pub struct List {
    items: Vec<Range<usize>>,
    height: usize,
}

impl List {
    /// Non-interactive space above the item (section title, gap), then its own rows.
    pub fn measure(&mut self, above: usize, rows: usize) {
        let start = self.height + above;
        self.height = start + rows;
        self.items.push(start..self.height);
    }

    pub fn viewport(
        &self,
        area: Rect,
        scroll: &mut Scroll,
        selected: Option<usize>,
        extra: usize,
    ) -> Viewport {
        let active = selected
            .and_then(|at| self.items.get(at))
            .map(|item| item.start..item.end + extra);
        let visible = scroll.visible(
            self.height + extra,
            usize::from(area.height),
            active.clone(),
        );
        let end = |item: &Range<usize>| {
            item.end
                + if active.as_ref().is_some_and(|a| item.start >= a.start) {
                    extra
                } else {
                    0
                }
        };
        let first = self
            .items
            .partition_point(|item| end(item) <= visible.start);
        let last = self.items.partition_point(|item| end(item) < visible.end);
        let items = first..self.items.len().min(last + 1);
        let selected_visible =
            active.is_some_and(|a| visible.start <= a.start && a.end <= visible.end);
        Viewport {
            area,
            visible,
            items,
            selected_visible,
        }
    }
}

pub struct Viewport {
    area: Rect,
    visible: Range<usize>,
    pub items: Range<usize>,
    pub selected_visible: bool,
}

/// What to paint of one item of a [`List`].
pub struct Item<'a> {
    /// For the row above the item.
    pub heading: Option<Line<'a>>,
    pub lines: Vec<Line<'a>>,
    /// Its fill while it is selected.
    pub selected: Option<RowFill>,
    /// The pointer, and the fill of the item under it.
    pub hover: Option<(Position, RowFill)>,
}

impl Viewport {
    /// Paints `item`, whose own rows begin at `start`.
    pub fn item<T: Action>(
        &self,
        frame: &mut Frame<'_>,
        start: usize,
        item: Item<'_>,
        target: Option<(&mut Hits<T>, T)>,
    ) {
        if let Some(heading) = item.heading {
            let fill = RowFill::default();
            self.paint::<T>(frame, start - 1, vec![heading], fill, /*target*/ None);
        }
        let hover = item
            .hover
            .filter(|(at, _)| self.contains(start, item.lines.len(), *at))
            .map(|(_, fill)| fill);
        let fill = item.selected.or(hover).unwrap_or_default();
        self.paint(frame, start, item.lines, fill, target);
    }

    fn contains(&self, start: usize, count: usize, point: Position) -> bool {
        self.area.contains(point)
            && (start..start + count)
                .contains(&(self.visible.start + usize::from(point.y - self.area.y)))
    }

    /// Paint the visible slice and register its actual cells, not the unclipped row.
    fn paint<T: Action>(
        &self,
        frame: &mut Frame<'_>,
        start: usize,
        mut lines: Vec<Line<'_>>,
        fill: RowFill,
        target: Option<(&mut Hits<T>, T)>,
    ) {
        let first = start.max(self.visible.start);
        let end = (start + lines.len()).min(self.visible.end);
        if end <= first {
            return;
        }
        let rect = Rect::new(
            self.area.x,
            self.area.y + (first - self.visible.start) as u16,
            self.area.width,
            (end - first) as u16,
        );
        lines.iter_mut().for_each(|line| fill.recolor(line));
        frame.render_widget(
            Paragraph::new(lines)
                .style(fill.style)
                .scroll(((first - start) as u16, 0)),
            rect,
        );
        if let Some((hits, key)) = target {
            hits.push(rect, key);
        }
    }
}

impl List {
    pub fn start(&self, index: usize) -> usize {
        self.items[index].start
    }

    /// The rows of all items.
    pub fn height(&self) -> usize {
        self.height
    }
}
