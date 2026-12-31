//! Draws a long list: its search field, and below it a window of whole rows
//! that follows the keyboard and keeps its height while someone types.

use std::{
    cell::{Cell, OnceCell},
    ops::Range,
};

use super::{
    collapsible::List,
    field::{boxed, field_rows},
    ink::{self, secondary},
    Block, FieldKind, Node, Painter, Theme,
};
use crate::tui::{
    line_editor_view::{editor_viewport, EditorPresentation, EditorWindow},
    render::display_width,
    surface::search::{LongList, Shown},
};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

/// The lines a window has for rows. With the search, a title and a frame, the
/// surface then fits on a terminal of 24 lines. What is open in the window
/// comes on top.
const WINDOW: usize = 10;

const LABEL: &str = "Search";

/// Cells between the label, the field and the count.
const GAP: usize = 2;

/// A row as drawn. A block is shown whole or not at all, so one that can't
/// be cut, such as a picture, needs nothing from the window.
struct Drawn {
    closed: Block,
    content: Option<Block>,
}

/// A list's rows, each drawn the first time the window asks for it.
struct Rows<'a> {
    painter: &'a Painter<'a>,
    list: &'a LongList,
    outer: usize,
    /// What the Collapsibles among all rows share, hidden ones too.
    shared: List,
    /// The width the actions of each row need.
    needs: Vec<usize>,
    drawn: Vec<OnceCell<Drawn>>,
}

impl Painter<'_> {
    pub(super) fn long_list(&self, list: &LongList, shown: &Shown, outer: usize) -> Block {
        let (shared, needs) = self.list(list.rows.iter().map(|row| &row.node), outer);
        let sections = list
            .rows
            .iter()
            .any(|row| matches!(row.node, Node::Collapsible { .. }));
        let (width, indent) = if sections {
            (shared.inset + shared.width, shared.inset + shared.indent)
        } else {
            (outer, self.gutter())
        };
        let rows = Rows {
            painter: self,
            list,
            outer,
            shared,
            needs,
            drawn: list.rows.iter().map(|_| OnceCell::new()).collect(),
        };
        let note = |text: String| {
            Block::plain(vec![Line::from(Span::styled(text, secondary()))]).indented(indent)
        };
        // A line for each count, also where there is nothing to count.
        let more = |mark: &str, count: usize| match count {
            0 => Block::plain(vec![Line::default()]),
            count => note(format!("{mark} {count} more")),
        };

        let searched = !shown.text.trim().is_empty();
        // The row the keyboard is on now, however it came there, or was on.
        let reading = match self.focused.map(|stop| (stop, list.row_of(stop))) {
            Some((_, Some(row))) => shown.rows.binary_search(&row).ok(),
            Some((stop, None)) if stop == list.focus => None,
            _ => shown.reading,
        };
        let (window, body) = if shown.rows.is_empty() {
            let mut none = note("No matches".to_owned());
            pad(&mut none, rows.resting_height());
            (0..0, none)
        } else if searched && reading.is_none() {
            rows.first_matches(&shown.rows, rows.resting_height(), &note("…".to_owned()))
        } else {
            let sequence = Sequence::new(&shown.rows, searched);
            let window = rows.window(&sequence, reading.unwrap_or(0));
            let mut body = rows.block(&sequence, window.clone());
            pad(&mut body, WINDOW);
            (window, body)
        };

        let mut block = self.search_field(list, shown, searched, width);
        block.append(more("↑", window.start));
        block.append(body);
        block.append(more("↓", shown.rows.len() - window.end));
        if list.cut > 0 {
            let cut = format!("{} more cannot be shown or searched", list.cut);
            block.append(note(cut));
        }
        block
    }

    /// The label, the field and the count, on one line `width` cells wide.
    fn search_field(&self, list: &LongList, shown: &Shown, searched: bool, width: usize) -> Block {
        let focus = Some(list.focus);
        let total = list.rows.len();
        let count = if searched {
            format!("{} of {total}", shown.rows.len())
        } else {
            format!("{total} items")
        };
        // Every count gets the room of the longest, so the field stands still.
        let widest = format!("{total} of {total}").len().max(count.len());
        let taken = self.gutter() + LABEL.len() + GAP + GAP + widest;
        let field = width.saturating_sub(taken).max(3);
        let inner = field - 2;
        let view = editor_viewport(
            &shown.text,
            shown.cursor,
            EditorPresentation::Plain,
            inner,
            EditorWindow::default(),
        );
        let fill = ink::wash();
        let caret = self
            .is_focused(focus)
            .then(|| characters_before(&view.value, view.cursor_column));
        let text = field_rows(&view.value, caret, FieldKind::Short, inner, fill);
        let text = text.into_iter().next().unwrap_or_default();
        let mut line = Line::from(vec![
            self.marker(focus),
            Span::styled(LABEL, self.label(focus, Theme::text_strong())),
            Span::raw(" ".repeat(GAP)),
        ]);
        line.spans.extend(boxed(text, field, inner, fill).spans);
        let gap = GAP + widest - count.len();
        line.spans.push(Span::raw(" ".repeat(gap)));
        line.spans.push(Span::styled(count, secondary()));
        self.control(vec![line], focus)
    }
}

/// The characters of `text` before `column`.
fn characters_before(text: &str, column: usize) -> usize {
    let mut width = 0;
    text.graphemes(/*is_extended*/ true)
        .take_while(|grapheme| {
            let before = width < column;
            width += display_width(grapheme);
            before
        })
        .map(|grapheme| grapheme.chars().count())
        .sum()
}

fn pad(block: &mut Block, height: usize) {
    if block.lines.len() < height {
        block.lines.resize(height, Line::default());
    }
}

/// Rows below each other, as indices into the list's.
struct Sequence<'a> {
    rows: &'a [usize],
    /// The agent's dividers stand between the rows it put them between, so
    /// not in a search.
    searched: bool,
}

impl<'a> Sequence<'a> {
    fn new(rows: &'a [usize], searched: bool) -> Self {
        Self { rows, searched }
    }
}

impl Rows<'_> {
    fn drawn(&self, row: usize) -> &Drawn {
        self.drawn[row].get_or_init(|| self.draw(row))
    }

    fn draw(&self, row: usize) -> Drawn {
        let painter = self.painter;
        let needed = self.needs[row];
        let row = &self.list.rows[row];
        if matches!(row.node, Node::Collapsible { .. }) {
            let (closed, content) = painter.collapsible_parts(&row.node, needed, &self.shared);
            return Drawn { closed, content };
        }
        let marked = Cell::new(row.focus.filter(|_| painter.is_focused(row.focus)));
        let painter = Painter {
            row: Some(&marked),
            ..*painter
        };
        let mut closed = painter.placed(&row.node, self.outer, self.list.align, |room| {
            painter.block(&row.node, room)
        });
        if closed.lines.is_empty() {
            // It counts as a row, so it has a line.
            closed.lines = painter.lead(vec![Line::default()], /*focus*/ None, /*at*/ 0);
        }
        if painter.is_focused(row.focus) {
            closed.focus = Some(0..closed.lines.len());
        }
        Drawn {
            closed,
            content: None,
        }
    }

    /// What stands between row `at` of `sequence` and the one above.
    fn between(&self, sequence: &Sequence<'_>, at: usize) -> Block {
        let Some(above) = at.checked_sub(1) else {
            return Block::default();
        };
        let [above, below] = [above, at].map(|at| &self.list.rows[sequence.rows[at]]);
        if below.divided && !sequence.searched {
            self.painter.block(&Node::Divider, self.outer)
        } else if self.painter.stands_apart(&above.node, &below.node) {
            Block::plain(vec![Line::default()])
        } else {
            Block::default()
        }
    }

    /// The lines row `at` of `sequence` takes while closed, with what stands
    /// above it.
    fn closed_height(&self, sequence: &Sequence<'_>, at: usize) -> usize {
        let row = self.drawn(sequence.rows[at]);
        self.between(sequence, at).lines.len() + row.closed.lines.len()
    }

    /// The part of `sequence` to show, with row `at` in it. What an item opens
    /// to doesn't count, and a row with other controls, which may open too,
    /// counts as one line: so opening moves nothing above it.
    fn window(&self, sequence: &Sequence<'_>, at: usize) -> Range<usize> {
        let rows = sequence.rows.len();
        let row = &self.list.rows[sequence.rows[at]];
        let fixed = row.focus.is_some() || matches!(row.node, Node::Collapsible { .. });
        let mut below = if fixed {
            self.closed_height(sequence, at)
        } else {
            1
        };
        for row in at + 1..rows {
            below += self.closed_height(sequence, row);
            if below >= WINDOW {
                break;
            }
        }
        let above = (WINDOW / 2).max(WINDOW.saturating_sub(below));
        let (mut start, mut used) = (at, 0);
        while start > 0 {
            let height = self.closed_height(sequence, start - 1);
            if used + height > above {
                break;
            }
            start -= 1;
            used += height;
        }
        let mut end = at;
        while end < rows {
            let height = self.closed_height(sequence, end);
            if end > at && used + height > WINDOW {
                break;
            }
            used += height;
            end += 1;
        }
        start..end
    }

    fn block(&self, sequence: &Sequence<'_>, window: Range<usize>) -> Block {
        let mut block = Block::default();
        for at in window.clone() {
            let row = self.drawn(sequence.rows[at]);
            if at > window.start {
                block.append(self.between(sequence, at));
            }
            let node = &self.list.rows[sequence.rows[at]].node;
            let (closed, content) = (row.closed.clone(), row.content.clone());
            block.append(self.painter.with_content(node, closed, content));
        }
        block
    }

    /// The lines the first rows take when nobody searches. The window keeps
    /// them while someone types.
    fn resting_height(&self) -> usize {
        let all: Vec<usize> = (0..self.list.rows.len()).collect();
        let sequence = Sequence::new(&all, /*searched*/ false);
        let window = self.window(&sequence, 0);
        self.block(&sequence, window).lines.len().max(WINDOW)
    }

    /// The first of `matches`, in `height` lines. An open item whose content
    /// doesn't fit has `dots` below its title.
    fn first_matches(
        &self,
        matches: &[usize],
        height: usize,
        dots: &Block,
    ) -> (Range<usize>, Block) {
        let sequence = Sequence::new(matches, /*searched*/ true);
        let mut block = Block::default();
        let mut end = 0;
        while end < matches.len() {
            let row = self.drawn(matches[end]);
            let title = self.closed_height(&sequence, end);
            let free = height.saturating_sub(block.lines.len());
            let content = row.content.as_ref().map(|content| {
                if title + content.lines.len() <= free {
                    content
                } else {
                    dots
                }
            });
            // The first match shows, however high it is.
            if end > 0 && title + content.map_or(0, |content| content.lines.len()) > free {
                break;
            }
            block.append(self.between(&sequence, end));
            let node = &self.list.rows[matches[end]].node;
            let (closed, content) = (row.closed.clone(), content.cloned());
            block.append(self.painter.with_content(node, closed, content));
            end += 1;
        }
        pad(&mut block, height);
        (0..end, block)
    }
}
