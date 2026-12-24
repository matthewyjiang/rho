//! Draws an `Items`: as many rows around the cursor as have room, with the
//! heading they are under and how many more there are.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use rho_a2ui::{AgentState, Group, Level, Row, Standing, State};

use super::{
    block_width, buttons::EDGE, display_width, flow, wrapped, Block, ButtonVariant, Control, Node,
    Painter, Theme, ROW_GAP,
};
use crate::tui::{
    render::truncate_one_line,
    surface::{
        list::{Head, ListRow, ListView, Menu, MenuLine},
        tree::Opened,
    },
};

/// How many lines of rows a list draws, unless the row under the cursor
/// alone takes more.
const WINDOW: usize = 20;

/// The columns before a row, where the cursor's mark is.
const LEAD: usize = 2;

/// How far what a row opens to is indented.
const INDENT: usize = 4;

/// The rows drawn, and where the cursor's is among their lines.
struct Window {
    rows: std::ops::Range<usize>,
    block: Block,
}

impl Window {
    /// The lines around row `at` of `count`, each row drawn by `draw`.
    fn around(at: usize, count: usize, draw: impl Fn(usize) -> Block) -> Self {
        let mut middle = draw(at);
        let mut above: Vec<Block> = Vec::new();
        let mut below: Vec<Block> = Vec::new();
        let mut used = middle.lines.len();
        let mut rows = at..at + 1;
        while used < WINDOW && (rows.start > 0 || rows.end < count) {
            if rows.end < count {
                let block = draw(rows.end);
                used += block.lines.len();
                below.push(block);
                rows.end += 1;
            }
            if used < WINDOW && rows.start > 0 {
                let block = draw(rows.start - 1);
                used += block.lines.len();
                above.push(block);
                rows.start -= 1;
            }
        }
        let mut block = Block::default();
        for part in above.into_iter().rev() {
            block.lines.extend(part.lines);
        }
        block.append(std::mem::take(&mut middle));
        for part in below {
            block.lines.extend(part.lines);
        }
        Self { rows, block }
    }
}

impl Painter<'_> {
    pub(super) fn items(
        &self,
        focus: usize,
        view: &ListView,
        opened: &[Opened],
        width: usize,
    ) -> Block {
        let focused = self.is_focused(Some(focus));
        let mut block = Block::default();
        block.append(Block::plain(self.list_head(&view.head, focused, width)));
        if let Some(menu) = &view.menu {
            block.append(self.menu(menu, focused, width));
            return block;
        }
        if view.rows.is_empty() {
            let none = if view.head.narrowed {
                "Nothing matches"
            } else {
                "Nothing here"
            };
            let mut empty = Block::plain(wrapped(none, width, Theme::dim()));
            empty.focus = focused.then_some(0..empty.lines.len());
            block.append(empty);
            return block;
        }
        let at = view.cursor.unwrap_or(0).min(view.rows.len() - 1);
        let draw = |row: usize| {
            let on = focused && row == at;
            let opened = opened.iter().find(|opened| opened.row == row);
            self.list_row(view, row, opened, on, width)
        };
        let window = Window::around(at, view.rows.len(), draw);
        let more = |rows: &[ListRow], arrow: &str| {
            let item = |row: &&ListRow| matches!(row, ListRow::Item { .. });
            let items = rows.iter().filter(item).count();
            (items > 0).then(|| {
                let text = format!("{}{arrow} {items} more", " ".repeat(LEAD));
                Line::from(Span::styled(text, Theme::dim()))
            })
        };
        let (start, end) = (window.rows.start, window.rows.end);
        block.lines.extend(more(&view.rows[..start], "↑"));
        // The heading that the first row drawn is under stays in view.
        if !matches!(view.rows[start], ListRow::Heading { .. }) {
            let heading = |row: &ListRow| matches!(row, ListRow::Heading { .. });
            if let Some(heading) = view.rows[..start].iter().rposition(heading) {
                let row = self.list_row(view, heading, None, /*on*/ false, width);
                block.lines.extend(row.lines);
            }
        }
        block.append(window.block);
        block.lines.extend(more(&view.rows[end..], "↓"));
        block
    }

    /// How many items there are and stand how, then what was chosen.
    fn list_head(&self, head: &Head, focused: bool, width: usize) -> Vec<Line<'static>> {
        let gap = || Span::raw(" ".repeat(ROW_GAP));
        let total = if head.narrowed {
            format!("{} of {}", head.shown, head.total)
        } else {
            head.total.to_string()
        };
        let mut counts = vec![Span::styled(total, Theme::text_strong())];
        for (standing, count) in &head.counts {
            let style = if head.only == Some(*standing) {
                self.label(None, Theme::input_prompt())
            } else {
                Theme::dim()
            };
            counts.push(gap());
            counts.push(Span::styled(format!("{} {count}", standing.label()), style));
        }
        let mut lines = flow(counts, width);
        let mut chosen: Vec<Span<'static>> = Vec::new();
        if let Some(caret) = head.caret {
            let split = head.query.char_indices().nth(caret);
            let (before, after) = head
                .query
                .split_at(split.map_or(head.query.len(), |(at, _)| at));
            let room = width.saturating_sub(3).max(1);
            let caret_style = Theme::accent().add_modifier(Modifier::REVERSED);
            let mut rest = after.chars();
            let under = rest.next().unwrap_or(' ').to_string();
            // The end nearest the caret stays in view.
            let skip = display_width(before).saturating_sub(room.saturating_sub(1));
            let before: String = before.chars().skip(skip).collect();
            let left = room.saturating_sub(display_width(&before) + 1);
            lines.push(Line::from(vec![
                Span::styled("/ ", Theme::accent()),
                Span::styled(before, Theme::text()),
                Span::styled(under, caret_style),
                Span::styled(truncate_one_line(rest.as_str(), left), Theme::text()),
            ]));
        } else if !head.query.is_empty() {
            chosen.push(Span::styled(format!("/ {}", head.query), Theme::accent()));
        }
        let by = |word: &str, what: &Option<String>| {
            let what = what.as_ref()?;
            Some(Span::styled(format!("{word} {what}"), Theme::dim()))
        };
        let picked = head.picked.iter();
        chosen.extend(picked.map(|picked| Span::styled(picked.clone(), Theme::accent())));
        chosen.extend(by("by", &head.grouping));
        chosen.extend(by("sort", &head.order));
        let unseen = head.unseen;
        if unseen.new > 0 || (focused && unseen.moved > 0) {
            let news = match (unseen.new, unseen.moved) {
                (0, moved) => format!("{moved} moved"),
                (new, 0) => format!("{new} new"),
                (new, moved) => format!("{new} new, {moved} moved"),
            };
            chosen.push(Span::styled(news, Theme::warning()));
        }
        let mut spaced = Vec::new();
        for span in chosen {
            if !spaced.is_empty() {
                spaced.push(gap());
            }
            spaced.push(Span::styled(
                truncate_one_line(&span.content, width),
                span.style,
            ));
        }
        lines.extend(flow(spaced, width));
        lines
    }

    fn menu(&self, menu: &Menu, focused: bool, width: usize) -> Block {
        if menu.lines.is_empty() {
            return Block::plain(wrapped("Nothing to filter by", width, Theme::dim()));
        }
        let draw = |at: usize| {
            let on = focused && at == menu.at;
            let mut spans = vec![lead(on)];
            match &menu.lines[at] {
                MenuLine::Title(title) => {
                    spans.push(Span::styled(title.clone(), Theme::text_strong()));
                }
                MenuLine::Pick {
                    name,
                    count,
                    picked,
                    single,
                    ..
                } => {
                    let mark = match (single, picked) {
                        (true, true) => "●",
                        (true, false) => "○",
                        (false, true) => "■",
                        (false, false) => "□",
                    };
                    let style = if *picked || on {
                        Theme::accent()
                    } else {
                        Theme::dim()
                    };
                    spans.push(Span::styled(format!("{mark} "), style));
                    let count = format!(" {count}");
                    let room = width.saturating_sub(LEAD + 2 + count.len());
                    spans.push(Span::styled(truncate_one_line(name, room), row_label(on)));
                    spans.push(Span::styled(count, Theme::dim()));
                }
            }
            Block {
                lines: vec![Line::from(spans)],
                focus: on.then_some(0..1),
            }
        };
        let window = Window::around(menu.at, menu.lines.len(), draw);
        let more = |count: usize, arrow: &str| {
            let text = format!("{}{arrow} {count} more", " ".repeat(LEAD));
            (count > 0).then(|| Line::from(Span::styled(text, Theme::dim())))
        };
        let mut block = Block::default();
        block.lines.extend(more(window.rows.start, "↑"));
        let left = menu.lines.len() - window.rows.end;
        block.append(window.block);
        block.lines.extend(more(left, "↓"));
        block
    }

    fn list_row(
        &self,
        view: &ListView,
        at: usize,
        opened: Option<&Opened>,
        on: bool,
        width: usize,
    ) -> Block {
        let mut block = Block::default();
        match &view.rows[at] {
            ListRow::Heading {
                group,
                name,
                count,
                standings,
                folded,
            } => {
                let marker = if *folded { "▸ " } else { "▾ " };
                let style = match group {
                    Group::Standing(Standing::NeedsYou) => Theme::warning(),
                    Group::Standing(_) | Group::Value(_) | Group::Rest => Theme::text(),
                };
                let mut side = format!(" {count}");
                if !matches!(group, Group::Standing(_)) {
                    for (standing, count) in standings {
                        side += &format!(" · {} {count}", standing.label());
                    }
                }
                let room = width.saturating_sub(LEAD + 2);
                let name = truncate_one_line(name, room.saturating_sub(4));
                let side = truncate_one_line(&side, room.saturating_sub(display_width(&name)));
                block.lines.push(Line::from(vec![
                    lead(on),
                    Span::styled(marker, Theme::dim()),
                    Span::styled(name, self.on(on, style.add_modifier(Modifier::BOLD))),
                    Span::styled(side, Theme::dim()),
                ]));
            }
            ListRow::Asks { folded } => {
                let text = if *folded == 0 {
                    "▾ show fewer".to_owned()
                } else {
                    format!("▸ {folded} more")
                };
                block.lines.push(Line::from(vec![
                    lead(on),
                    Span::styled(text, self.on(on, Theme::dim())),
                ]));
            }
            ListRow::Item {
                row,
                open,
                line,
                at: place,
                ..
            } => {
                let mut spans = vec![lead(on)];
                let marker = if *open { "▾ " } else { "▸ " };
                spans.push(Span::styled(marker, Theme::dim()));
                let room = width.saturating_sub(LEAD + 2);
                spans.extend(self.item(row, on, room));
                block.lines.push(Line::from(spans));
                let mut line = line.clone();
                if place.is_none() {
                    line.push("no longer in the list".to_owned());
                }
                let agent = row.agent.as_ref();
                line.extend(agent.map(|agent| said_of(agent.state).to_owned()));
                if !line.is_empty() {
                    let room = width.saturating_sub(INDENT);
                    let text = truncate_one_line(&line.join(" · "), room);
                    block
                        .lines
                        .push(indented(Line::from(Span::styled(text, Theme::dim()))));
                }
                let inner = width.saturating_sub(INDENT).max(1);
                if let Some(ask) = &row.ask {
                    let lines = wrapped(&ask.text, inner, Theme::text());
                    block.lines.extend(lines.into_iter().map(indented));
                }
                let answers = opened.map_or(&[][..], |opened| &opened.answers);
                if !answers.is_empty() {
                    block.append(self.answers(answers, inner).indented(INDENT));
                }
                if let Some(details) = opened.and_then(|opened| opened.details.as_ref()) {
                    block.append(self.details(details, inner).indented(INDENT));
                }
            }
        }
        if on && block.focus.is_none() {
            block.focus = Some(0..block.lines.len());
        }
        block
    }

    fn details(&self, details: &Node, width: usize) -> Block {
        match details {
            Node::Card(content) => self.card(content, width),
            details => self.block(details, width),
        }
    }

    /// An item's mark and title, with how bad it is and its age at the end.
    fn item(&self, row: &Row, on: bool, width: usize) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        let mut room = width;
        if let Some(state) = row.state {
            spans.push(Span::styled(format!("{} ", mark(state)), style(state)));
            room = room.saturating_sub(2);
        }
        let mut side = Vec::new();
        if let Some(level) = row.level {
            let style = match level {
                Level::Critical => Theme::error(),
                Level::High => Theme::warning(),
                Level::Medium | Level::Low => Theme::dim(),
            };
            side.push(Span::styled(format!(" {}", level.label()), style));
        }
        if let Some(age) = row.age(self.now) {
            let age = truncate_one_line(&age, 10);
            side.push(Span::styled(format!(" {age:>4}"), Theme::dim()));
        }
        let taken: usize = side.iter().map(|span| display_width(&span.content)).sum();
        let room = room.saturating_sub(taken).max(1);
        spans.extend(cell(&row.title, room, row_label(on)));
        spans.extend(side);
        spans
    }

    fn answers(&self, answers: &[usize], width: usize) -> Block {
        let mut block = Block::default();
        let mut row = Vec::new();
        let mut used = 0;
        for &focus in answers {
            let control = self.view.tree.focusables.get(focus);
            let Some(Control::Answer { option, .. }) = control.map(|control| &control.control)
            else {
                continue;
            };
            let option = truncate_one_line(option, width.saturating_sub(2 * EDGE).max(1));
            let lines = self.button(
                focus,
                &option,
                ButtonVariant::Default,
                /*least*/ 0,
                width,
            );
            let taken = block_width(&lines);
            if used + taken > width {
                block.append(Block::beside(std::mem::take(&mut row)));
                used = 0;
            }
            used += taken + ROW_GAP;
            row.push((taken, self.control(lines, Some(focus))));
        }
        block.append(Block::beside(row));
        block
    }

    /// `style` as the row under the cursor has it.
    fn on(&self, on: bool, style: Style) -> Style {
        if on {
            style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            style
        }
    }
}

fn said_of(agent: AgentState) -> &'static str {
    match agent {
        AgentState::NeedsYou => "agent needs you",
        AgentState::Working => "agent working",
        AgentState::Ended => "agent ended",
    }
}

/// The mark of a state. Each has a shape of its own, so none is told by its
/// color alone.
pub(super) fn mark(state: State) -> &'static str {
    match state {
        State::Failed => "✗",
        State::NeedsYou => "◆",
        State::Disabled => "⊘",
        State::Running => "◐",
        State::Cancelled => "■",
        State::Waiting => "▷",
        State::Blocked => "□",
        State::Unknown => "?",
        State::Skipped => "–",
        State::Passed => "●",
    }
}

fn style(state: State) -> Style {
    match state {
        State::Failed => Theme::error(),
        State::NeedsYou => Theme::warning(),
        State::Running => Theme::accent(),
        State::Passed => Theme::success(),
        State::Disabled
        | State::Cancelled
        | State::Waiting
        | State::Blocked
        | State::Unknown
        | State::Skipped => Theme::dim(),
    }
}

/// `text` in exactly `width` columns.
pub(super) fn cell(text: &str, width: usize, style: Style) -> Vec<Span<'static>> {
    let text = truncate_one_line(text, width);
    let pad = width.saturating_sub(display_width(&text));
    vec![Span::styled(text, style), Span::raw(" ".repeat(pad))]
}

fn lead(on: bool) -> Span<'static> {
    if on {
        Span::styled("▌ ", Theme::accent())
    } else {
        Span::raw("  ")
    }
}

/// The name of a row, as the cursor finds it.
fn row_label(on: bool) -> Style {
    if on {
        Theme::accent().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Theme::text()
    }
}

fn indented(mut line: Line<'static>) -> Line<'static> {
    line.spans.insert(0, Span::raw(" ".repeat(INDENT)));
    line
}
