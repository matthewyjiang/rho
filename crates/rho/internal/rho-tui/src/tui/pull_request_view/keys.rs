//! The keys of `/pr`, and how it draws: a list, or one pull request, with what
//! it asks above the footer.

use std::{borrow::Cow, sync::LazyLock, time::Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::{Constraint, Layout, Position},
    text::Line,
    Frame,
};
use rho_protocol::{ForgePullRequestAction, PullRequestActionKind};
use rho_tui_parts::{Pane, Scroll, Text};

use super::{
    super::{
        composer_buffer::{ComposerEditKey, EditOutcome},
        panel_text::indented_wrapped_lines,
        panels::{docked, then, Kind, Offered, Paint, Panel, Row, Section, Then, Typing, View},
        request_focus::KeyHold,
        window::Side,
        Theme,
    },
    prompt::{self, Asked, Confirm, Enter as Answer, Mode},
    rows::Key,
    PullRequestView, Scope,
};

pub(super) const NAME: &str = "PR";

pub(in crate::tui) const KIND: Kind = Kind {
    name: Cow::Borrowed(NAME),
    side: Side::Right,
    open: |app| docked(app.new_pull_request_view()),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Do {
    // In the list.
    Select(isize),
    SelectPage(isize),
    Open,
    Fold,
    ClearFilter,
    // On one.
    Scroll(isize),
    ScrollPage(isize),
    Edge(isize),
    Next(isize),
    Merge,
    Ready,
    Draft,
    Comment,
    Browser,
    Unlink,
    Back,
    // While it asks.
    Send,
    ReallyMerge,
    NextMethod,
    ReallyUnlink,
    NextSession,
    Cancel,
}

static SECTIONS: LazyLock<Vec<Section<Do>>> = LazyLock::new(|| {
    use Do::*;
    use KeyCode::*;
    vec![
        Section::new(
            "List",
            [
                Row::new([(Up, Select(-1)), (Down, Select(1))], "Select"),
                Row::new([(Enter, Open)], "Open pull request").in_footer(5),
                Row::new([(Enter, Fold)], "Fold or unfold").in_footer(5),
                Row::new(
                    [(Home, Select(isize::MIN)), (End, Select(isize::MAX))],
                    "First or last",
                ),
                Row::new(
                    [(PageUp, SelectPage(-1)), (PageDown, SelectPage(1))],
                    "Scroll a page",
                ),
                Row::new([(Esc, ClearFilter)], "Clear filter").in_footer(6),
            ],
        ),
        Section::new(
            "Pull request",
            [
                Row::new([(Up, Scroll(-1)), (Down, Scroll(1))], "Scroll"),
                Row::new(
                    [(PageUp, ScrollPage(-1)), (PageDown, ScrollPage(1))],
                    "Scroll a page",
                ),
                Row::new(
                    [(Home, Edge(isize::MIN)), (End, Edge(isize::MAX))],
                    "Top or bottom",
                ),
                Row::new([(Tab, Next(1)), (BackTab, Next(-1))], "Next or previous PR"),
                Row::new([(Char('m'), Merge)], "Merge").in_footer(9),
                Row::new([(Char('r'), Ready)], "Mark ready").in_footer(9),
                Row::new([(Char('r'), Draft)], "Mark as draft"),
                Row::new([(Char('c'), Comment)], "Comment").in_footer(7),
                Row::new([(Char('o'), Browser)], "Open in browser").in_footer(2),
                Row::new([(Char('u'), Unlink)], "Unlink"),
                Row::new([(Esc, Back)], "Back to list").in_footer(8),
            ],
        ),
        Section::prompts([
            Row::new([(Enter, Send)], "Send").in_footer(9),
            Row::new([(Enter, ReallyMerge)], "Merge").in_footer(9),
            Row::new([(Tab, NextMethod)], "Change method").in_footer(7),
            Row::new([(Enter, ReallyUnlink)], "Unlink").in_footer(9),
            Row::new([(Tab, NextSession)], "Change session").in_footer(7),
            Row::new([(Esc, Cancel)], "Cancel").in_footer(8),
        ]),
    ]
});

impl View for PullRequestView {
    fn scroll(&mut self, _at: Position) -> &mut Scroll {
        if self.list().is_some() {
            if let Scope::Family(family) = &mut self.scope {
                return &mut family.list.scroll;
            }
        }
        &mut self.text.scroll
    }

    fn text_at(&mut self, _at: Position) -> Option<&mut Text> {
        self.list().is_none().then_some(&mut self.text)
    }

    fn typing(&self) -> Typing {
        if self.hold != KeyHold::Released || !matches!(self.mode, Mode::Browse) {
            Typing::Everything
        } else if self.list().is_some() {
            Typing::Filter
        } else {
            Typing::Nothing
        }
    }

    fn takes_lines(&self) -> bool {
        self.hold == KeyHold::Released && matches!(self.mode, Mode::Comment { .. })
    }

    fn text(&mut self, key: KeyEvent) {
        let now = Instant::now();
        if self.hold != KeyHold::Released {
            return self.hold.key_ignored(now);
        }
        self.notice = None;
        match &mut self.mode {
            Mode::Comment { text, .. } => {
                if let Some(width) = self.painted_width.get() {
                    text.retain_paint(/*view_start*/ 0, prompt::comment_width(width));
                }
                if let Some(edit) = ComposerEditKey::from_key(key) {
                    if let EditOutcome::VerticalEdge(direction) = text.apply_edit(edit) {
                        text.move_vertically(direction);
                    }
                }
                self.keep_draft();
            }
            Mode::Confirm(confirm) if key.code == KeyCode::Enter => {
                confirm.enter(now);
            }
            // There is no other choice to go to.
            Mode::Confirm(_) if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) => {}
            // Anything else was not meant as an answer.
            Mode::Confirm(_) => self.mode = Mode::Browse,
            Mode::Browse => {
                if let Some(list) = self.list_mut() {
                    match key.code {
                        KeyCode::Char(typed) => list.type_text(&typed.to_string()),
                        KeyCode::Backspace => list.untype(),
                        _ => {}
                    }
                }
            }
        }
    }

    fn paste(&mut self, pasted: &str) {
        if self.hold != KeyHold::Released {
            return self.hold.key_ignored(Instant::now());
        }
        match &mut self.mode {
            Mode::Comment { text, .. } => text.insert_text(pasted),
            Mode::Confirm(_) => {}
            Mode::Browse => {
                if let Some(list) = self.list_mut() {
                    list.type_text(pasted);
                }
            }
        }
        self.keep_draft();
    }

    fn pinned(&self, width: usize) -> Vec<Line<'static>> {
        self.prompt_lines(width)
    }

    /// A comment left so is there again with the same key.
    fn left(&mut self) {
        self.mode = Mode::Browse;
    }
}

impl Panel for PullRequestView {
    type Action = Do;
    /// A row of the list.
    type Row = Key;

    fn sections(&self) -> &[Section<Do>] {
        &SECTIONS
    }

    fn offers(&self, action: Do) -> bool {
        if self.hold != KeyHold::Released || matches!(self.scope, Scope::Deciding(_)) {
            return false;
        }
        match &self.mode {
            Mode::Comment { .. } => {
                matches!(action, Do::Send | Do::Cancel | Do::ScrollPage(_))
            }
            Mode::Confirm(confirm) => match (action, &confirm.what) {
                // To look once more before answering.
                (Do::Cancel | Do::Scroll(_) | Do::ScrollPage(_) | Do::Edge(_), _) => true,
                (Do::ReallyMerge, Asked::Merge { .. }) => confirm.takes_enter(),
                (Do::NextMethod, Asked::Merge { methods, .. }) => methods.len() > 1,
                (Do::ReallyUnlink, Asked::Unlink(_)) => confirm.takes_enter(),
                (Do::NextSession, Asked::Unlink(linkers)) => linkers.len() > 1,
                _ => false,
            },
            Mode::Browse => match self.list() {
                Some(list) => match action {
                    Do::Select(_) | Do::SelectPage(_) => true,
                    Do::Open => list.on_fold() == Some(false),
                    Do::Fold => list.on_fold() == Some(true),
                    Do::ClearFilter => list.is_filtered(),
                    _ => false,
                },
                None => self.offers_on_one(action),
            },
        }
    }

    fn act(&mut self, action: Offered<Do>) -> Then {
        self.notice = None;
        match action.action() {
            Do::Select(by) => self.list_mut()?.step(by),
            Do::SelectPage(pages) => self.list_mut()?.page(pages),
            Do::Open | Do::Fold => {
                let (id, session) = self.list_mut()?.enter()?;
                self.open(id, session);
            }
            Do::ClearFilter => self.list_mut()?.clear_filter(),
            Do::Scroll(by) | Do::Edge(by) => self.text.scroll.by(by),
            Do::ScrollPage(pages) => self.text.scroll.page(pages),
            Do::Next(by) => self.step(by),
            Do::Merge => self.ask_to_merge(Instant::now()),
            Do::Ready => self.want_forge(ForgePullRequestAction::Ready, /*seen*/ None),
            Do::Draft => self.want_forge(ForgePullRequestAction::Draft, /*seen*/ None),
            Do::Comment => self.begin_comment(),
            Do::Browser => self.open_in_browser(),
            Do::Unlink => {
                let what = Asked::Unlink(self.linkers());
                let confirm = Confirm::new(self.shown.clone()?, what, Instant::now());
                self.mode = Mode::Confirm(confirm);
            }
            Do::Back => self.back_to_list(),
            Do::Send => self.send_comment(),
            Do::ReallyMerge | Do::ReallyUnlink => {
                let Mode::Confirm(confirm) = &mut self.mode else {
                    return None;
                };
                if confirm.enter(Instant::now()) == Answer::Confirms {
                    self.confirmed();
                }
            }
            Do::NextMethod | Do::NextSession => {
                if let Mode::Confirm(confirm) = &mut self.mode {
                    confirm.next_choice();
                }
            }
            Do::Cancel => self.mode = Mode::Browse,
        }
        // Sent before anything may take the panel's place.
        self.wanted.as_ref()?;
        then(|app| {
            app.refresh_pull_request_view();
        })
    }

    fn select(&mut self, row: Key) -> bool {
        self.list_mut().is_some_and(|list| list.select_row(row))
    }

    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, paint: Paint<'_, Self>) {
        let width = usize::from(pane.body.width);
        if let Scope::Deciding(tree) = &self.scope {
            let Some(Err(why)) = tree else {
                return pane.empty(frame, Line::styled(" Loading…", Theme::dim()));
            };
            let text = format!("could not list the sessions: {why}");
            let lines = indented_wrapped_lines(&text, /*indent*/ 1, width, Theme::warning());
            return pane.lines(frame, &lines);
        }
        if let Some(list) = self.list_mut() {
            return list.draw(frame, pane, paint);
        }
        if self.shown.is_some() {
            pane.lines(frame, &[self.strip(width)]);
            let [_, body] =
                Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(pane.body);
            pane.body = body;
        }
        let mut text = std::mem::take(&mut self.text);
        text.wrap(width, Theme::generation(), |width| self.body_lines(width));
        text.draw(frame, pane, /*reveal*/ None);
        self.text = text;
    }
}

impl PullRequestView {
    /// What works on the one on screen while nothing is asked.
    fn offers_on_one(&self, action: Do) -> bool {
        // One act at a time.
        let free = self.under_way.is_none();
        let allows = |action| free && self.allows(action).is_some();
        match action {
            Do::Scroll(_) | Do::ScrollPage(_) | Do::Edge(_) => true,
            Do::Next(_) => self.listed().0.len() > 1,
            Do::Merge => allows(PullRequestActionKind::Merge),
            Do::Ready => allows(PullRequestActionKind::Ready),
            Do::Draft => allows(PullRequestActionKind::Draft),
            Do::Comment => allows(PullRequestActionKind::Comment),
            Do::Browser => self.shown.is_some(),
            Do::Unlink => free && !self.linkers().is_empty(),
            Do::Back => self.opened().is_some(),
            _ => false,
        }
    }

    fn back_to_list(&mut self) {
        let shown = self.shown.clone();
        if let Some(family) = self.family_mut() {
            family.opened = None;
            // Its row may be elsewhere by now, as after a merge.
            if let Some(id) = shown {
                family.list.select(&id);
            }
        }
    }

    fn send_comment(&mut self) {
        let Mode::Comment { text, .. } = &self.mode else {
            return;
        };
        let body = text.text().trim().to_owned();
        if body.is_empty() {
            self.mode = Mode::Browse;
        } else {
            self.want_forge(ForgePullRequestAction::Comment { body }, /*seen*/ None);
        }
    }
}
