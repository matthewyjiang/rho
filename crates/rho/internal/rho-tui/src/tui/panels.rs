//! What a side panel is. A panel names its keys, their texts and what each
//! does once: its footer, its `?` list, its key handling and its clicks all
//! read that, so none of them can name a key that does something else.

use std::{any::Any, borrow::Cow, sync::LazyLock, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Position, Rect},
    style::Modifier,
    text::{Line, Span},
    Frame,
};
use rho_tui_parts::{Hits, Pane, PaneLook, Scroll, Text};

use super::{
    display_width,
    key_hints::{fit, fit_lines, hint, Hint},
    window::Side,
    App, Theme,
};

/// Keys with one text. Each key has its own action, as `↑` and `↓` do.
pub(super) struct Row<A> {
    keys: Vec<(KeyCode, A)>,
    text: Cow<'static, str>,
    /// See [`Row::in_footer`]. 0 is not in it.
    rank: u8,
}

impl<A: Copy> Row<A> {
    pub(super) fn new(
        keys: impl Into<Vec<(KeyCode, A)>>,
        text: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            keys: keys.into(),
            text: text.into(),
            rank: 0,
        }
    }

    /// Shows it in the footer too. Where space is short, the lowest ranks go
    /// first.
    pub(super) fn in_footer(self, rank: u8) -> Self {
        Self { rank, ..self }
    }

    fn label(&self) -> String {
        let names = self.keys.iter().map(|(code, _)| match code {
            // crossterm says "Return" on macOS; every other hint says "Enter".
            KeyCode::Enter => "Enter".into(),
            KeyCode::Up => "↑".into(),
            KeyCode::Down => "↓".into(),
            KeyCode::Left => "←".into(),
            KeyCode::Right => "→".into(),
            KeyCode::PageUp => "PgUp".into(),
            KeyCode::PageDown => "PgDn".into(),
            KeyCode::Delete => "Delete".into(),
            KeyCode::BackTab => "Shift+Tab".into(),
            other => other.to_string(),
        });
        let label = names.collect::<Vec<_>>().join("/");
        label.replace("↑/↓", "↑↓").replace("←/→", "←→")
    }

    /// As key hints are written, in lowercase after the key.
    fn hint(&self) -> Hint {
        let mut rest = self.text.chars();
        let first = rest.next().into_iter().flat_map(char::to_lowercase);
        let text: String = first.chain(rest).collect();
        hint(format!("{} {text}", self.label()), self.rank)
    }
}

/// Rows under one heading of the `?` list.
pub(super) struct Section<A> {
    title: Option<Cow<'static, str>>,
    rows: Vec<Row<A>>,
}

impl<A> Section<A> {
    pub(super) fn new(title: impl Into<Cow<'static, str>>, rows: impl Into<Vec<Row<A>>>) -> Self {
        Self {
            title: Some(title.into()),
            rows: rows.into(),
        }
    }

    /// The keys of prompts that take every key. Only the footer shows them.
    pub(super) fn prompts(rows: impl Into<Vec<Row<A>>>) -> Self {
        Self {
            title: None,
            rows: rows.into(),
        }
    }
}

/// Which keys are typed text just now rather than shortcuts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Typing {
    Nothing,
    /// Letters filter the panel. `?` still shows its keys.
    Filter,
    /// A prompt in the panel takes every key.
    Everything,
}

impl Typing {
    fn takes(self, code: KeyCode) -> bool {
        self != Self::Nothing && matches!(code, KeyCode::Char(_))
    }
}

/// An action its panel offered a moment ago. Only the lookup here makes one,
/// so nothing acts that the footer and the `?` list would not show.
pub(super) struct Offered<A>(A);

impl<A: Copy> Offered<A> {
    pub(super) fn action(&self) -> A {
        self.0
    }
}

/// What is left for the app to do after a panel acted.
pub(super) type Then = Option<Box<dyn FnOnce(&mut App) + Send>>;

pub(super) fn then(step: impl FnOnce(&mut App) + Send + 'static) -> Then {
    Some(Box::new(step))
}

/// A cell that does what a key does, on `row` where it has one.
pub(super) struct Click<P: Panel> {
    pub(super) row: Option<P::Row>,
    pub(super) action: P::Action,
}

impl<P: Panel> rho_tui_parts::Action for Click<P> {
    type Key = P::Action;

    fn key(&self) -> P::Action {
        self.action
    }
}

pub(super) struct Paint<'a, P: Panel> {
    pub(super) focused: bool,
    pub(super) pointer: Option<Position>,
    pub(super) now: Instant,
    pub(super) clicks: &'a mut Hits<Click<P>>,
}

/// The part of a panel that does not depend on its actions.
pub(super) trait View: Any + Send {
    /// What the wheel moves at `at`.
    /// Whose scrollbar is right of it, too.
    fn scroll(&mut self, at: Position) -> &mut Scroll;
    /// The text at `at`, where that can be selected.
    fn text_at(&mut self, _at: Position) -> Option<&mut Text> {
        None
    }
    fn typing(&self) -> Typing {
        Typing::Nothing
    }
    /// Whether the prompt it asks takes several lines. Shift+Enter then adds
    /// one, and so does a line break in a paste that comes as single keys.
    fn takes_lines(&self) -> bool {
        false
    }
    /// A key that no row takes just now.
    fn text(&mut self, _key: KeyEvent) {}
    fn paste(&mut self, _text: &str) {}
    /// How many lines the footer's hints may take. All of them are kept free,
    /// so that the body doesn't change its height with what is offered.
    fn footer_lines(&self) -> usize {
        1
    }
    /// Lines above the footer.
    fn pinned(&self, _width: usize) -> Vec<Line<'static>> {
        Vec::new()
    }
    /// The keyboard went back to the chat.
    fn left(&mut self) {}
    /// Whether closing would lose something typed. It then says so.
    fn holds_text(&mut self) -> bool {
        false
    }
}

/// A view docked beside the chat. The host draws the frame, the footer and
/// the `?` list, and has the keys every panel has ([`HOST`]).
pub(super) trait Panel: View + Sized {
    type Action: Copy + PartialEq + Send + Sync;
    /// What a click selects before its action runs.
    type Row: Clone + Send;

    /// Every key it has, whatever works just now.
    fn sections(&self) -> &[Section<Self::Action>];
    /// Whether `action` would do something now.
    fn offers(&self, action: Self::Action) -> bool;
    fn act(&mut self, action: Offered<Self::Action>) -> Then;
    /// Selects the row a click is on; `false` when that is all the click does,
    /// or the row is gone.
    fn select(&mut self, _row: Self::Row) -> bool {
        true
    }
    /// Its title and button while it has its side to itself.
    fn header(&self) -> Option<(String, &'static str, Self::Action)> {
        None
    }
    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, paint: Paint<'_, Self>);
}

/// What every panel's keys do besides its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostAction {
    Tab(isize),
    Close,
    Chat,
    Keys,
}

/// No panel gives one of these keys another use, but for `Esc`, with which
/// it may step back inside itself first.
static HOST: LazyLock<[Row<HostAction>; 4]> = LazyLock::new(|| {
    use HostAction::*;
    [
        Row::new(
            [(KeyCode::Left, Tab(-1)), (KeyCode::Right, Tab(1))],
            "Switch tab",
        )
        .in_footer(3),
        Row::new([(KeyCode::Char('q'), Close)], "Close panel").in_footer(4),
        Row::new([(KeyCode::Esc, Chat)], "Back to chat").in_footer(1),
        Row::new([(KeyCode::Char('?'), Keys)], "All keys").in_footer(9),
    ]
});

pub(super) enum Press {
    Done(Then),
    Host(HostAction),
}

/// A place in [`Panels`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PanelId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostClick {
    Close,
    Open(PanelId),
}

impl rho_tui_parts::Action for HostClick {
    type Key = HostAction;

    fn key(&self) -> HostAction {
        match self {
            Self::Close => HostAction::Close,
            Self::Open(_) => HostAction::Tab(1),
        }
    }
}

/// What the host knows of a panel it draws. `tabs` are all of its side.
pub(super) struct Dock<'a> {
    pub(super) tabs: &'a [(PanelId, &'a str)],
    pub(super) active: PanelId,
    pub(super) focused: bool,
    pub(super) pointer: Option<Position>,
    pub(super) now: Instant,
}

/// Any [`Panel`], as [`docked`] makes it: the only reader of its keys.
pub(super) trait AnyPanel: Send {
    fn key(&mut self, key: KeyEvent, tabs: usize) -> Press;
    /// A press of the left button. A target takes it before the scrollbar, and
    /// that before the text.
    fn press(&mut self, at: Position) -> Then;
    /// The pointer moved with the button held since [`Self::press`].
    fn drag(&mut self, at: Position);
    /// The text that was selected.
    fn release(&mut self, at: Position) -> Option<String>;
    fn draw(&mut self, frame: &mut Frame<'_>, area: Rect, dock: Dock<'_>) -> Hits<HostClick>;
    /// What the wheel moves at `at`: the panel, or its `?` list.
    fn scroll(&mut self, at: Position) -> &mut Scroll;
    fn view(&self) -> &dyn View;
    fn view_mut(&mut self) -> &mut dyn View;
}

pub(super) fn docked<P: Panel>(panel: P) -> Box<dyn AnyPanel> {
    Box::new(Docked {
        panel,
        clicks: Hits::default(),
        keys: None,
        pressed: None,
    })
}

struct Docked<P: Panel> {
    panel: P,
    /// Those of the last frame.
    clicks: Hits<Click<P>>,
    /// The `?` list, while it shows in the panel's place.
    keys: Option<Scroll>,
    /// Where the pointer took hold of a scrollbar or a text.
    pressed: Option<Position>,
}

/// What `code` does in `rows`.
fn pressed<'a, A: Copy + 'a>(
    rows: impl Iterator<Item = &'a Row<A>> + 'a,
    code: KeyCode,
) -> impl Iterator<Item = A> + 'a {
    let same = move |row: KeyCode| match (row, code) {
        (KeyCode::Char(row), KeyCode::Char(code)) => row.eq_ignore_ascii_case(&code),
        _ => row == code,
    };
    let keys = rows.flat_map(|row| row.keys.iter());
    keys.filter_map(move |(row, action)| same(*row).then_some(*action))
}

fn footer_line(hints: &[Hint], width: usize) -> Line<'static> {
    let hints = fit(hints, width.saturating_sub(2));
    Line::styled(format!(" {hints}"), Theme::dim())
}

impl<P: Panel> Docked<P> {
    /// The text at `at`, unless the `?` list covers it.
    fn text_at(&mut self, at: Position) -> Option<&mut Text> {
        match self.keys {
            Some(_) => None,
            None => self.panel.text_at(at),
        }
    }

    fn offered(&self, action: P::Action) -> Option<Offered<P::Action>> {
        self.panel.offers(action).then_some(Offered(action))
    }

    fn rows(&self) -> impl Iterator<Item = &Row<P::Action>> + Clone {
        let sections = self.panel.sections().iter();
        sections.flat_map(|section| section.rows.iter())
    }

    fn host_rows(&self, tabs: usize) -> impl Iterator<Item = &'static Row<HostAction>> {
        let typing = self.panel.typing();
        HOST.iter().filter(move |row| match row.keys[0].1 {
            // Arrows move the caret in a prompt.
            HostAction::Tab(_) => tabs > 1 && typing != Typing::Everything,
            HostAction::Close => typing == Typing::Nothing,
            HostAction::Chat => true,
            HostAction::Keys => typing != Typing::Everything,
        })
    }

    fn footer(&self, tabs: usize, width: usize) -> Vec<Line<'static>> {
        let typing = self.panel.typing();
        let works = |(code, action): &(KeyCode, P::Action)| {
            !typing.takes(*code) && self.panel.offers(*action)
        };
        let own = self.rows().filter(|row| row.keys.iter().any(works));
        let esc = own.clone().any(|row| row.keys[0].0 == KeyCode::Esc);
        let host = self
            .host_rows(tabs)
            .filter(|row| !(esc && row.keys[0].0 == KeyCode::Esc));
        let hints: Vec<Hint> = own
            .filter(|row| row.rank > 0)
            .map(Row::hint)
            .chain(host.map(Row::hint))
            .collect();
        let count = self.panel.footer_lines();
        let mut lines = fit_lines(&hints, width.saturating_sub(2), count);
        lines.resize(count, String::new());
        let styled = |hints| Line::styled(format!(" {hints}"), Theme::dim());
        lines.into_iter().map(styled).collect()
    }

    fn key_list(&self, tabs: usize) -> Vec<Line<'static>> {
        fn lines<'a, A: Copy + 'a>(
            rows: impl Iterator<Item = &'a Row<A>>,
        ) -> Vec<(String, String)> {
            rows.map(|row| (row.label(), row.text.to_string()))
                .collect()
        }
        let titled = |section: &Section<P::Action>| {
            let title = section.title.as_ref()?.to_string();
            Some((title, lines(section.rows.iter())))
        };
        let mut groups: Vec<_> = self.panel.sections().iter().filter_map(titled).collect();
        groups.push(("Panel".to_owned(), lines(self.host_rows(tabs))));
        let keys = groups.iter().flat_map(|(_, rows)| rows);
        let width = keys.map(|(key, _)| display_width(key)).max().unwrap_or(0);
        let mut list = Vec::new();
        for (title, rows) in groups {
            if !list.is_empty() {
                list.push(Line::default());
            }
            list.push(Line::styled(format!(" {title}"), Theme::dim()));
            list.extend(rows.into_iter().map(|(key, text)| {
                let gap = " ".repeat(width - display_width(&key) + 2);
                Line::from(vec![
                    Span::styled(format!(" {key}{gap}"), Theme::text_strong()),
                    Span::styled(text, Theme::text()),
                ])
            }));
        }
        list
    }
}

impl<P: Panel> AnyPanel for Docked<P> {
    fn key(&mut self, key: KeyEvent, tabs: usize) -> Press {
        let typing = self.panel.typing();
        let mut code = key.code;
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && matches!(code, KeyCode::Char(_))
        {
            // Never let a panel's Ctrl+C clear the message box. Alt+Y is no `y`.
            match (key.modifiers, code) {
                (KeyModifiers::CONTROL, KeyCode::Char('c')) if typing == Typing::Everything => {
                    code = KeyCode::Esc;
                }
                (KeyModifiers::CONTROL, KeyCode::Char('c')) => {
                    return Press::Host(HostAction::Chat)
                }
                _ => return Press::Done(None),
            }
        }
        if let Some(scroll) = &mut self.keys {
            match code {
                KeyCode::Esc | KeyCode::Char('?' | 'q') => self.keys = None,
                KeyCode::Up | KeyCode::Char('k') => scroll.by(-1),
                KeyCode::Down | KeyCode::Char('j') => scroll.by(1),
                KeyCode::PageUp => scroll.page(-1),
                KeyCode::PageDown => scroll.page(1),
                KeyCode::Home => scroll.by(isize::MIN),
                KeyCode::End => scroll.by(isize::MAX),
                _ => {}
            }
            return Press::Done(None);
        }
        let shift_enter = code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::SHIFT);
        if shift_enter && self.panel.takes_lines() {
            self.panel.text(key);
            return Press::Done(None);
        }
        let action = pressed(self.rows(), code)
            .filter(|_| !typing.takes(code))
            .find_map(|action| self.offered(action));
        if let Some(action) = action {
            return Press::Done(self.panel.act(action));
        }
        let host = pressed(self.host_rows(tabs), code).next();
        match host {
            Some(HostAction::Keys) => self.keys = Some(Scroll::default()),
            Some(action) => return Press::Host(action),
            None => self.panel.text(key),
        }
        Press::Done(None)
    }

    fn press(&mut self, at: Position) -> Then {
        self.pressed = None;
        let Some(click) = self.clicks.at(at) else {
            self.pressed = Some(at);
            if !self.scroll(at).press(at) {
                if let Some(text) = self.text_at(at) {
                    text.press(at);
                }
            }
            return None;
        };
        let action = click.action;
        if let Some(row) = click.row.clone() {
            if !self.panel.select(row) {
                return None;
            }
        }
        let action = self.offered(action)?;
        self.panel.act(action)
    }

    fn drag(&mut self, at: Position) {
        let Some(pressed) = self.pressed else {
            return;
        };
        if !self.scroll(pressed).drag(at) {
            if let Some(text) = self.text_at(pressed) {
                text.drag(at);
            }
        }
    }

    fn release(&mut self, at: Position) -> Option<String> {
        let pressed = self.pressed.take()?;
        if self.scroll(pressed).release() {
            return None;
        }
        self.text_at(pressed)?.release(at)
    }

    fn draw(&mut self, frame: &mut Frame<'_>, area: Rect, dock: Dock<'_>) -> Hits<HostClick> {
        let look = PaneLook {
            surface: Theme::surface(),
            line: Theme::dim().add_modifier(Modifier::DIM),
            bar: Theme::scrollbar(),
        };
        let mut pane = Pane::draw(frame, area, look, dock.pointer);
        let width = usize::from(pane.body.width);
        let mut host = Hits::default();
        let mut clicks = Hits::default();
        let close = Span::styled("×", Theme::dim());
        let name = dock.tabs.iter().find(|(id, _)| *id == dock.active);
        let name = name.map_or("", |(_, name)| name);
        let strong = |title: String| Span::styled(title, Theme::text_strong());
        if self.keys.is_none() && dock.tabs.len() > 1 {
            if let Some(room) = pane.action(frame, close, Some((&mut host, HostClick::Close))) {
                let tabs: Vec<_> = dock
                    .tabs
                    .iter()
                    .map(|(id, name)| {
                        let style = if *id == dock.active {
                            Theme::list_selection().style.patch(Theme::text_strong())
                        } else {
                            Theme::dim()
                        };
                        (HostClick::Open(*id), Span::styled(*name, style))
                    })
                    .collect();
                let active = HostClick::Open(dock.active);
                pane.tabs(frame, room, &tabs, active, &mut host);
            }
        } else if let Some((title, button, action)) =
            self.panel.header().filter(|_| self.keys.is_none())
        {
            let target = self.offered(action).map(|_| Click { row: None, action });
            let button = Span::styled(button, Theme::warning());
            let target = target.map(|target| (&mut clicks, target));
            pane.header(frame, strong(title), button, target);
        } else {
            let title = match self.keys {
                Some(_) => format!("{name} keys"),
                None => name.to_owned(),
            };
            let target = Some((&mut host, HostClick::Close));
            pane.header(frame, strong(title), close, target);
        }
        if let Some(mut scroll) = self.keys.take() {
            let list = self.key_list(dock.tabs.len());
            let mut hints = vec![hint("Esc back", 1)];
            // The footer and the gap above it take two.
            if list.len() + 2 > usize::from(pane.body.height) {
                hints.insert(0, hint("↑↓ scroll", 0));
            }
            let hints = if dock.focused { hints } else { Vec::new() };
            pane.footer(frame, vec![Line::default(), footer_line(&hints, width)]);
            let shown = scroll.visible(list.len(), usize::from(pane.body.height), None);
            pane.lines(frame, &list[shown]);
            pane.bar(frame, pane.body, &mut scroll);
            self.keys = Some(scroll);
        } else {
            let mut footer = self.panel.pinned(width);
            if dock.focused {
                footer.extend(self.footer(dock.tabs.len(), width));
            }
            pane.footer(frame, footer);
            let paint = Paint {
                focused: dock.focused,
                pointer: dock.pointer,
                now: dock.now,
                clicks: &mut clicks,
            };
            self.panel.draw(frame, &mut pane, paint);
        }
        self.clicks = clicks;
        host
    }

    fn scroll(&mut self, at: Position) -> &mut Scroll {
        match &mut self.keys {
            Some(list) => list,
            None => self.panel.scroll(at),
        }
    }

    fn view(&self) -> &dyn View {
        &self.panel
    }

    fn view_mut(&mut self) -> &mut dyn View {
        &mut self.panel
    }
}

/// A panel that can be opened.
pub(super) struct Kind {
    pub(super) name: Cow<'static, str>,
    pub(super) side: Side,
    /// An extension's panel will need its script here, which makes this an
    /// `Arc<dyn Fn>`. Nothing else here takes a panel to be built in.
    pub(super) open: fn(&mut App) -> Box<dyn AnyPanel>,
}

/// The only list of panels, in the order of their tabs.
pub(super) struct Panels {
    kinds: Vec<Kind>,
    /// What was opened, the latest last and each once.
    opened: Vec<PanelId>,
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            kinds: vec![
                super::sessions_view::KIND,
                super::diff_view::KIND,
                super::pull_request_view::KIND,
                super::background_view::KIND,
                super::todo_view::KIND,
            ],
            opened: Vec::new(),
        }
    }
}

impl Panels {
    pub(super) fn on(&self, side: Side) -> Vec<(PanelId, &str)> {
        let kinds = self.kinds.iter().enumerate();
        kinds
            .filter(|(_, kind)| kind.side == side)
            .map(|(at, kind)| (PanelId(at), kind.name.as_ref()))
            .collect()
    }

    pub(super) fn named(&self, name: &str) -> PanelId {
        let at = self.kinds.iter().position(|kind| kind.name == name);
        PanelId(at.expect("a registered panel"))
    }

    pub(super) fn kind(&self, id: PanelId) -> &Kind {
        &self.kinds[id.0]
    }

    pub(super) fn opened(&mut self, id: PanelId) {
        self.opened.retain(|other| *other != id);
        self.opened.push(id);
    }

    /// What a side's toggle opens: its last tab, or else its first.
    pub(super) fn next(&self, side: Side) -> Option<PanelId> {
        let mut opened = self.opened.iter().rev().copied();
        opened
            .find(|id| self.kind(*id).side == side)
            .or_else(|| Some(self.on(side).first()?.0))
    }

    #[cfg(test)]
    pub(super) fn register(&mut self, kind: Kind) {
        self.kinds.push(kind);
    }
}

#[cfg(test)]
#[path = "panels_tests.rs"]
pub(super) mod tests;
