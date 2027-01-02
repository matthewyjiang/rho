//! What each key does in the list. Letters filter until Tab was pressed, so
//! no letter acts on a session by accident.

use std::{path::Path, sync::LazyLock, time::Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{layout::Position, text::Line, Frame};
use rho_protocol::{Ask, InputAnswer, SessionId};
use rho_tui_parts::{Pane, Scroll};

use super::{nodes::Node, SessionsView};
use crate::tui::{
    approval::{ApprovalChoice, ApprovalPrompt, Offer},
    line_editor::LineEditor,
    panels::{then, Offered, Paint, Panel, Row, Section, Then, Typing, View},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Do {
    Step(isize),
    First,
    Last,
    Page(isize),
    Fold,
    Unfold,
    Open,
    Delete,
    ClearFilter,
    Actions,
    // After Tab.
    New,
    Message,
    Rename,
    Stop,
    CopyId,
    Back,
    // On a request.
    Answer,
    Allow,
    AllowForSession,
    Deny,
    ReadAll,
    NextRequest,
    ScrollRequest(isize),
    // In a dialog.
    Send,
    SaveTitle,
    NextField,
    Start,
    Worktree(bool),
    ReallyStop,
    ReallyDelete,
    LeaveDialog,
}

static SECTIONS: LazyLock<Vec<Section<Do>>> = LazyLock::new(|| {
    use Do::*;
    use KeyCode::*;
    vec![
        Section::new(
            "List",
            [
                Row::new([(Up, Step(-1)), (Down, Step(1))], "Select"),
                Row::new([(Enter, Open)], "Open session"),
                Row::new([(Left, Fold), (Right, Unfold)], "Fold or unfold"),
                Row::new([(Home, First), (End, Last)], "First or last"),
                Row::new([(PageUp, Page(-1)), (PageDown, Page(1))], "Scroll a page"),
                Row::new([(KeyCode::Delete, Do::Delete)], "Delete session"),
                Row::new([(Esc, ClearFilter)], "Clear filter").in_footer(5),
                Row::new([(Tab, Actions)], "More actions").in_footer(10),
            ],
        ),
        Section::new(
            "After Tab",
            [
                Row::new([(Char('n'), New)], "New session").in_footer(5),
                Row::new([(Char('m'), Message)], "Send message").in_footer(8),
                Row::new([(Char('r'), Rename)], "Rename session").in_footer(6),
                Row::new([(Char('s'), Stop)], "Stop turn").in_footer(7),
                Row::new([(Char('c'), CopyId)], "Copy session ID"),
                Row::new([(Esc, Back)], "Back to filter").in_footer(4),
            ],
        ),
        Section::new(
            "Answer a request",
            [
                Row::new([(Tab, Answer)], "Answer request").in_footer(10),
                Row::new([(Enter, ReadAll)], "Read full request").in_footer(13),
                Row::new([(Char('y'), Allow)], "Allow once").in_footer(12),
                Row::new([(Char('a'), AllowForSession)], "Allow for session").in_footer(10),
                Row::new([(Char('d'), Deny)], "Deny").in_footer(11),
                Row::new(
                    [(PageUp, ScrollRequest(-1)), (PageDown, ScrollRequest(1))],
                    "Scroll request",
                ),
                Row::new([(Tab, NextRequest)], "Skip to next"),
            ],
        ),
        // A docked list has 29 columns for these.
        Section::prompts([
            Row::new([(Enter, Send)], "Send message").in_footer(4),
            Row::new([(Enter, SaveTitle)], "Save title").in_footer(4),
            Row::new([(Enter, NextField)], "Next").in_footer(4),
            Row::new([(Enter, Start)], "Start").in_footer(4),
            Row::new([(Tab, Worktree(/*on*/ true))], "New worktree").in_footer(3),
            Row::new([(Tab, Worktree(/*on*/ false))], "No worktree").in_footer(4),
            Row::new([(Enter, ReallyStop)], "Stop turn").in_footer(4),
            Row::new([(Enter, ReallyDelete)], "Delete session").in_footer(4),
            Row::new([(Esc, LeaveDialog)], "Cancel").in_footer(2),
        ]),
    ]
});

/// What letters do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Letters {
    #[default]
    Filter,
    /// They act on the selected row.
    Act,
}

/// What is typed or confirmed over the list.
#[derive(Debug)]
pub(super) enum Dialog {
    /// Typing a message for a session, which steers its turn when one is
    /// under way as the message is sent, and starts its next when none is.
    Message {
        session: SessionId,
        text: LineEditor,
    },
    /// Typing a session's title.
    Rename {
        session: SessionId,
        text: LineEditor,
    },
    /// Typing what a new session starts with.
    New { new: NewSession, step: NewStep },
    /// Enter does what cannot be undone.
    Confirm {
        what: Confirm,
        session: SessionId,
        title: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Confirm {
    Stop,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NewStep {
    /// The folder it works in.
    Folder,
    /// Its first prompt.
    Prompt,
}

/// A session being started, as typed so far.
#[derive(Clone, Debug)]
pub(super) struct NewSession {
    pub(super) folder: LineEditor,
    pub(super) worktree: bool,
    pub(super) prompt: LineEditor,
}

impl Dialog {
    /// The field being typed in.
    pub(super) fn field(&self) -> Option<&LineEditor> {
        match self {
            Self::Message { text, .. } | Self::Rename { text, .. } => Some(text),
            Self::New {
                new,
                step: NewStep::Folder,
            } => Some(&new.folder),
            Self::New {
                new,
                step: NewStep::Prompt,
            } => Some(&new.prompt),
            Self::Confirm { .. } => None,
        }
    }

    fn field_mut(&mut self) -> Option<&mut LineEditor> {
        match self {
            Self::Message { text, .. } | Self::Rename { text, .. } => Some(text),
            Self::New {
                new,
                step: NewStep::Folder,
            } => Some(&mut new.folder),
            Self::New {
                new,
                step: NewStep::Prompt,
            } => Some(&mut new.prompt),
            Self::Confirm { .. } => None,
        }
    }
}

/// What the approval `node` asks for lets the person choose, if it asks for
/// one.
pub(super) fn offer(node: &Node) -> Option<Offer> {
    match &node.ask.as_ref()?.1.ask {
        Ask::Approval(ask) => Some(ApprovalPrompt::of_daemon_ask(ask).offer()),
        _ => None,
    }
}

/// What `offer` has for the list, where some of the request may be cut off
/// (`is_cut`). A stranger wrote what the bot asks, so nobody allows it where
/// they can't see all of it: `Enter` opens the chat, which shows it to the end.
fn choices_here(offer: Offer, is_cut: bool) -> Vec<ApprovalChoice> {
    let mut choices = offer.choices().to_vec();
    match offer {
        Offer::Bot { .. } if is_cut => {
            choices.retain(|&choice| choice != ApprovalChoice::AllowOnce);
        }
        Offer::Bot { .. } | Offer::Capability => {}
    }
    choices
}

impl View for SessionsView {
    fn scroll(&mut self, _at: Position) -> &mut Scroll {
        &mut self.scroll.list
    }

    fn typing(&self) -> Typing {
        match (&self.dialog, self.letters) {
            (Some(_), _) => Typing::Everything,
            (None, Letters::Filter) => Typing::Filter,
            (None, Letters::Act) => Typing::Nothing,
        }
    }

    fn text(&mut self, key: KeyEvent) {
        self.notice = None;
        if let Some(dialog) = &mut self.dialog {
            if let Some(field) = dialog.field_mut() {
                edit(field, key.code);
            }
            return;
        }
        match (self.letters, key.code) {
            (Letters::Filter, KeyCode::Char(typed)) => {
                self.filter.push(typed);
                self.filter_changed();
            }
            (Letters::Filter, KeyCode::Backspace) => {
                self.filter.pop();
                self.filter_changed();
            }
            (Letters::Act, KeyCode::Char(_)) if !self.choices().is_empty() => {
                self.ignore_answer(Instant::now());
            }
            _ => {}
        }
    }

    fn paste(&mut self, text: &str) {
        // One line each: a pasted line break reads as a space.
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(dialog) = &mut self.dialog {
            if let Some(field) = dialog.field_mut() {
                field.insert_text(&text);
            }
        } else if self.letters == Letters::Filter {
            self.filter.push_str(&text);
            self.filter_changed();
        }
    }

    fn pinned(&self, width: usize) -> Vec<Line<'static>> {
        self.notice_lines(width)
    }

    fn left(&mut self) {
        self.letters = Letters::Filter;
        self.mark_ask(/*on_screen*/ false, Instant::now());
    }

    /// Every answer to a request shows, in a docked list too.
    fn footer_lines(&self) -> usize {
        let asks = || self.selected_node().and_then(offer).is_some();
        let answering = self.dialog.is_none() && self.letters == Letters::Act && asks();
        1 + usize::from(answering)
    }

    /// Whether closing now would drop something typed.
    fn holds_text(&mut self) -> bool {
        let holds = match &self.dialog {
            Some(Dialog::Message { text, .. }) => !text.value.trim().is_empty(),
            Some(Dialog::New { new, .. }) => !new.prompt.value.trim().is_empty(),
            Some(Dialog::Rename { .. } | Dialog::Confirm { .. }) | None => false,
        };
        if holds {
            self.say("Enter sends it, Esc goes back");
        }
        holds
    }
}

impl Panel for SessionsView {
    type Action = Do;
    /// The entry's key.
    type Row = String;

    fn sections(&self) -> &[Section<Do>] {
        &SECTIONS
    }

    fn header(&self) -> Option<(String, &'static str, Do)> {
        Some((self.title.clone(), "+ New", Do::New))
    }

    fn offers(&self, action: Do) -> bool {
        if let Some(dialog) = &self.dialog {
            return match (dialog, action) {
                (_, Do::LeaveDialog) | (Dialog::Message { .. }, Do::Send) => true,
                (Dialog::Rename { .. }, Do::SaveTitle) => true,
                (Dialog::New { new, .. }, Do::Worktree(on)) => new.worktree != on,
                (Dialog::New { step, .. }, Do::NextField) => *step == NewStep::Folder,
                (Dialog::New { step, .. }, Do::Start) => *step == NewStep::Prompt,
                (Dialog::Confirm { what, .. }, Do::ReallyStop) => *what == Confirm::Stop,
                (Dialog::Confirm { what, .. }, Do::ReallyDelete) => *what == Confirm::Delete,
                _ => false,
            };
        }
        let acts = self.letters == Letters::Act;
        let node = self.selected_node();
        // Bot chats and channels have no session management actions.
        let managed = node.filter(|node| node.is_managed());
        let asks_approval = || node.and_then(offer).is_some();
        let answers = |choice| {
            acts && self.choices().contains(&choice)
                && self.answerable_ask(Instant::now()).is_some()
        };
        // Enter opens the chat, which shows a cut request to the end.
        let cut =
            || acts && asks_approval() && !self.choices().contains(&ApprovalChoice::AllowOnce);
        match action {
            Do::Step(_) | Do::First | Do::Last | Do::Fold | Do::Unfold | Do::New => true,
            Do::Page(_) => !acts,
            Do::ScrollRequest(_) | Do::Back => acts,
            Do::Open => !cut(),
            Do::ReadAll => cut(),
            Do::Delete => managed.is_some(),
            Do::ClearFilter => !acts && !self.filter.is_empty(),
            Do::Actions => !acts && !asks_approval(),
            Do::Answer => !acts && asks_approval(),
            // A turn waiting on a request takes neither a steer nor a prompt.
            Do::Message => managed.is_some_and(|node| !node.asks()),
            Do::Rename => managed.is_some_and(|node| node.ask.is_none()),
            Do::Stop => managed.is_some_and(|node| node.in_progress),
            Do::CopyId => node.is_some_and(|node| node.session.is_some()),
            Do::Allow => answers(ApprovalChoice::AllowOnce),
            Do::AllowForSession => answers(ApprovalChoice::AllowForSession),
            Do::Deny => answers(ApprovalChoice::Deny),
            Do::NextRequest => acts && self.ask_after_selected().is_some(),
            Do::Send
            | Do::SaveTitle
            | Do::NextField
            | Do::Start
            | Do::Worktree(_)
            | Do::ReallyStop
            | Do::ReallyDelete
            | Do::LeaveDialog => false,
        }
    }

    fn act(&mut self, action: Offered<Do>) -> Then {
        self.notice = None;
        match action.action() {
            Do::Step(by) => self.step(by),
            Do::First => self.select_row(0),
            Do::Last => self.select_row(usize::MAX),
            Do::Page(pages) => self.step_page(pages),
            Do::Fold => self.fold(),
            Do::Unfold => self.unfold(),
            Do::Open | Do::ReadAll => return self.open_selected(),
            Do::Delete => self.confirm(Confirm::Delete),
            Do::ClearFilter => {
                self.filter.clear();
                self.filter_changed();
            }
            Do::Actions | Do::Answer => {
                self.letters = Letters::Act;
                // What letters act on stays, though the list still loads.
                self.settled = true;
            }
            Do::New => self.begin_new(),
            Do::Message => self.begin_message(),
            Do::Rename => self.begin_rename(),
            Do::Stop => self.confirm(Confirm::Stop),
            Do::CopyId => {
                let id = self.selected_node()?.session.as_ref()?.to_string();
                return then(move |app| app.copy_text(&id, Instant::now()));
            }
            Do::Back => self.letters = Letters::Filter,
            Do::Allow => self.answer(InputAnswer::AllowOnce),
            Do::AllowForSession => self.answer(InputAnswer::AllowForSession),
            Do::Deny => self.answer(InputAnswer::Deny { reason: None }),
            Do::NextRequest => {
                let next = self.ask_after_selected()?;
                self.select_row(next);
            }
            Do::ScrollRequest(pages) => self.scroll_ask(pages),
            Do::Send | Do::SaveTitle | Do::NextField | Do::Start => self.submit(),
            Do::Worktree(on) => {
                if let Some(Dialog::New { new, .. }) = &mut self.dialog {
                    new.worktree = on;
                }
            }
            Do::ReallyStop | Do::ReallyDelete => self.confirmed(),
            Do::LeaveDialog => self.leave_dialog(),
        }
        None
    }

    fn select(&mut self, row: String) -> bool {
        let is_it = |at: &super::Row| self.nodes[at.node].key == row;
        let Some(at) = self.rows.iter().position(is_it) else {
            return false;
        };
        self.letters = Letters::Filter;
        self.select_row(at);
        true
    }

    fn draw(&mut self, frame: &mut Frame<'_>, pane: &mut Pane, paint: Paint<'_, Self>) {
        self.draw_list(frame, pane, paint);
    }
}

impl SessionsView {
    /// What the selected approval can be answered with here.
    fn choices(&self) -> Vec<ApprovalChoice> {
        let offer = self.selected_node().and_then(offer);
        offer.map_or_else(Vec::new, |offer| {
            choices_here(offer, self.scroll.ask_cut.get())
        })
    }

    fn confirmed(&mut self) {
        if let Some(Dialog::Confirm { what, session, .. }) = self.dialog.take() {
            match what {
                Confirm::Stop => self.stop(session),
                Confirm::Delete => self.delete(session),
            }
        }
    }

    /// Runs what the field was for.
    fn submit(&mut self) {
        match self.dialog.take() {
            Some(Dialog::Message { session, text }) => {
                if !text.value.trim().is_empty() {
                    self.send_message(session, text.value);
                }
            }
            Some(Dialog::Rename { session, text }) => {
                if !text.value.trim().is_empty() {
                    self.rename(session, text.value);
                }
            }
            Some(Dialog::New {
                new,
                step: NewStep::Folder,
            }) => {
                let absolute = Path::new(new.folder.value.trim()).is_absolute();
                // Kept, so the path is fixed rather than typed again.
                let step = if absolute {
                    NewStep::Prompt
                } else {
                    self.say("the folder must be an absolute path");
                    NewStep::Folder
                };
                self.dialog = Some(Dialog::New { new, step });
            }
            Some(Dialog::New {
                new,
                step: NewStep::Prompt,
            }) => {
                if new.prompt.value.trim().is_empty() {
                    self.put_new_aside(new);
                } else {
                    self.start(new);
                }
            }
            // Confirmed in `confirm_key`.
            Some(Dialog::Confirm { .. }) | None => {}
        }
    }

    /// Goes back to the row. What was typed waits for the same key.
    pub(super) fn leave_dialog(&mut self) {
        match self.dialog.take() {
            Some(Dialog::Message { session, text }) => {
                self.put_aside(session, text.value);
            }
            Some(Dialog::New { new, .. }) => self.put_new_aside(new),
            Some(Dialog::Rename { .. } | Dialog::Confirm { .. }) | None => {}
        }
    }

    /// Asks before `what` is done to the selected session.
    fn confirm(&mut self, what: Confirm) {
        let Some(node) = self.selected_node() else {
            return;
        };
        if what == Confirm::Delete && node.here {
            return self.say("this session is open here");
        }
        let Some(session) = node.session.clone() else {
            return;
        };
        let title = node.title.clone();
        self.dialog = Some(Dialog::Confirm {
            what,
            session,
            title,
        });
    }

    fn begin_message(&mut self) {
        let selected = self.selected_node();
        if let Some(session) = selected.and_then(|node| node.session.clone()) {
            let text = LineEditor::new(self.drafts.remove(&session).unwrap_or_default());
            self.dialog = Some(Dialog::Message { session, text });
        }
    }

    fn begin_rename(&mut self) {
        if let Some(node) = self.selected_node() {
            let text = LineEditor::new(node.title.clone());
            if let Some(session) = node.session.clone() {
                self.dialog = Some(Dialog::Rename { session, text });
            }
        }
    }

    fn begin_new(&mut self) {
        let new = self.new_draft.take().unwrap_or_else(|| {
            let folder = self
                .selected_node()
                .filter(|node| !node.project_path.as_os_str().is_empty())
                .map_or(self.launch.cwd.as_path(), |node| {
                    node.project_path.as_path()
                });
            NewSession {
                folder: LineEditor::new(folder.to_string_lossy()),
                worktree: false,
                prompt: LineEditor::new(""),
            }
        });
        self.dialog = Some(Dialog::New {
            new,
            step: NewStep::Folder,
        });
    }
}

fn edit(field: &mut LineEditor, code: KeyCode) {
    match code {
        KeyCode::Char(typed) => field.insert_char(typed),
        KeyCode::Backspace => field.backspace(),
        KeyCode::Delete => field.delete(),
        KeyCode::Left => field.move_cursor_left(),
        KeyCode::Right => field.move_cursor_right(),
        KeyCode::Home => field.move_cursor_home(),
        KeyCode::End => field.move_cursor_end(),
        _ => {}
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
