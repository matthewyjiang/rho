//! What each key does in the list. Letters filter until Tab was pressed, so
//! no letter acts on a session by accident.

use std::{path::Path, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_protocol::{Ask, InputAnswer, SessionId};

use super::{nodes::Node, SessionsView};
use crate::tui::{
    approval::{ApprovalChoice, ApprovalPrompt, Offer},
    key_hints::{hint, Hint},
    line_editor::LineEditor,
    overlay_panel::{is_copy_key, PanelKeyOutcome},
    session_states::SessionState,
};

/// The narrowest footer that names all of an approval's answers in full
/// beside `Esc`.
const ANSWERS_WIDTH: usize = 56;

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

impl SessionsView {
    pub(super) fn key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        self.notice = None;
        self.clicks.cancel();
        let chord = key.modifiers;
        // To the app Ctrl+C clears the message box, which the list hides.
        if chord == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
            return self.leave();
        }
        // Alt+Y is no `y`.
        if chord.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char(_))
        {
            return PanelKeyOutcome::Handled;
        }
        match (&self.dialog, self.letters) {
            (Some(Dialog::Confirm { .. }), _) => self.confirm_key(key),
            (Some(_), _) => self.field_key(key),
            (None, Letters::Filter) => self.search_key(key),
            (None, Letters::Act) => self.act_key(key),
        }
    }

    pub(in crate::tui) fn paste(&mut self, text: &str) {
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

    fn search_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match key.code {
            KeyCode::Tab => {
                self.letters = Letters::Act;
                // What letters act on stays, though the list still loads.
                self.settled = true;
            }
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.filter_changed();
            }
            KeyCode::Esc => return PanelKeyOutcome::Close,
            KeyCode::Backspace => {
                self.filter.pop();
                self.filter_changed();
            }
            KeyCode::Char(typed) => {
                self.filter.push(typed);
                self.filter_changed();
            }
            KeyCode::PageUp => self.step_page(-1),
            KeyCode::PageDown => self.step_page(1),
            _ => return self.list_key(key),
        }
        PanelKeyOutcome::Handled
    }

    /// What the selected approval can be answered with here.
    fn choices(&self) -> Vec<ApprovalChoice> {
        let offer = self.selected_node().and_then(offer);
        offer.map_or_else(Vec::new, |offer| {
            choices_here(offer, self.scroll.ask_cut.get())
        })
    }

    /// Whether the selected row is the bot's private chat.
    fn on_bot_chat(&self) -> bool {
        self.selected_node().is_some_and(|node| node.bot_chat)
    }

    fn act_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        let choices = self.choices();
        let offers = |choice| choices.contains(&choice);
        match key.code {
            KeyCode::Tab => self.next_ask(),
            KeyCode::Esc => self.letters = Letters::Filter,
            KeyCode::Char('y') if offers(ApprovalChoice::AllowOnce) => {
                self.answer(InputAnswer::AllowOnce)
            }
            KeyCode::Char('a') if offers(ApprovalChoice::AllowForSession) => {
                self.answer(InputAnswer::AllowForSession);
            }
            KeyCode::Char('d') if offers(ApprovalChoice::Deny) => {
                self.answer(InputAnswer::Deny { reason: None })
            }
            KeyCode::Char('m' | 'r' | 's' | 'n') if self.on_bot_chat() => {}
            KeyCode::Char('m') => self.begin_message(),
            KeyCode::Char('r') => self.begin_rename(),
            KeyCode::Char('s') => self.confirm(Confirm::Stop),
            KeyCode::Char('n') => self.begin_new(),
            // The shared copy key takes the session's id.
            KeyCode::Char(_) if is_copy_key(key) => return PanelKeyOutcome::Unhandled,
            KeyCode::PageUp => self.scroll_ask(-1),
            KeyCode::PageDown => self.scroll_ask(1),
            _ => return self.list_key(key),
        }
        PanelKeyOutcome::Handled
    }

    /// The keys that work the same whatever letters do.
    fn list_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match key.code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Home => self.select_row(0),
            KeyCode::End => self.select_row(usize::MAX),
            KeyCode::Right => self.unfold(),
            KeyCode::Left => self.fold(),
            KeyCode::Delete if self.on_bot_chat() => {}
            KeyCode::Delete => self.confirm(Confirm::Delete),
            // Closing the list opens the session.
            KeyCode::Enter if self.open_selected() => return PanelKeyOutcome::Close,
            _ => {}
        }
        PanelKeyOutcome::Handled
    }

    fn confirm_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match key.code {
            KeyCode::Enter | KeyCode::Esc => {}
            _ => return PanelKeyOutcome::Handled,
        }
        if let Some(Dialog::Confirm { what, session, .. }) = self.dialog.take() {
            match (key.code, what) {
                (KeyCode::Enter, Confirm::Stop) => self.stop(session),
                (KeyCode::Enter, Confirm::Delete) => self.delete(session),
                _ => {}
            }
        }
        PanelKeyOutcome::Handled
    }

    fn field_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match key.code {
            KeyCode::Enter => self.submit(),
            KeyCode::Esc => self.leave_dialog(),
            KeyCode::Tab => {
                if let Some(Dialog::New { new, .. }) = &mut self.dialog {
                    new.worktree = !new.worktree;
                }
            }
            code => {
                if let Some(field) = self.dialog.as_mut().and_then(Dialog::field_mut) {
                    edit(field, code);
                }
            }
        }
        PanelKeyOutcome::Handled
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

    /// Leaves what is typed or confirmed, else the list.
    fn leave(&mut self) -> PanelKeyOutcome {
        if self.dialog.is_none() {
            return PanelKeyOutcome::Close;
        }
        self.leave_dialog();
        PanelKeyOutcome::Handled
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

    /// Whether closing now would drop something typed.
    pub(super) fn holds_text(&self) -> bool {
        match &self.dialog {
            Some(Dialog::Message { text, .. }) => !text.value.trim().is_empty(),
            Some(Dialog::New { new, .. }) => !new.prompt.value.trim().is_empty(),
            Some(Dialog::Rename { .. } | Dialog::Confirm { .. }) | None => false,
        }
    }

    /// The key hints for `width` columns, in their order, each with its rank:
    /// the last go first, but `Esc` and what answers.
    pub(super) fn hints(&self, width: usize) -> Vec<Hint> {
        let node = self.selected_node();
        let is_managed = node.is_some_and(Node::is_managed);
        let row = self.selected_row().map(|at| self.rows[at]);
        let mut hints = Vec::new();
        match (&self.dialog, self.letters) {
            (None, Letters::Filter) => {
                if node.is_some() {
                    hints.push(hint("Enter open", 9));
                }
                hints.push(match node {
                    Some(node) if offer(node).is_some() => hint("Tab answer", 8),
                    _ => hint("Tab actions", 8),
                });
                match row {
                    Some(row) if row.children > 0 && row.unfolded => hints.push(hint("← fold", 4)),
                    Some(row) if row.children > 0 => hints.push(hint("→ unfold", 4)),
                    _ => {}
                }
                if is_managed {
                    hints.push(hint("Del delete", 3));
                }
                hints.push(hint("Esc close", 7));
            }
            (None, Letters::Act) => {
                if let Some(node) = node {
                    let answerable = self.answerable_ask(Instant::now()).is_some();
                    if offer(node).is_some() && answerable {
                        let choices = self.choices();
                        if !choices.contains(&ApprovalChoice::AllowOnce) {
                            hints.push(hint("Enter read it all", 14));
                        }
                        for choice in choices {
                            hints.push(match choice {
                                ApprovalChoice::AllowOnce => hint("y allow once", 14),
                                ApprovalChoice::AllowForSession if width < ANSWERS_WIDTH => {
                                    hint("a for session", 13)
                                }
                                ApprovalChoice::AllowForSession => hint("a allow for session", 13),
                                ApprovalChoice::Deny => hint("d deny", 12),
                            });
                        }
                    } else if is_managed && node.ask.is_none() {
                        hints.push(hint("m message", 10));
                    }
                    if is_managed {
                        if node.in_progress {
                            hints.push(hint("s stop", 9));
                        }
                        hints.push(hint("r rename", 8));
                    }
                }
                if !self.on_bot_chat() {
                    hints.push(hint("n new", 7));
                }
                if let Some(node) = node {
                    if node.session.is_some() {
                        hints.push(hint("c copy id", 6));
                    }
                    if is_managed {
                        hints.push(hint("Del delete", 5));
                    }
                    if self.ask_after_selected().is_some() {
                        hints.push(hint("Tab next", 4));
                    }
                    hints.push(hint("Enter open", 3));
                }
                hints.push(hint("Esc back", 11));
            }
            (Some(Dialog::Message { .. }), _) => {
                hints.push(hint("Enter send", 2));
                hints.push(hint("Esc back", 1));
            }
            (Some(Dialog::Rename { .. }), _) => {
                hints.push(hint("Enter rename", 2));
                hints.push(hint("Esc back", 1));
            }
            (Some(Dialog::New { new, step }), _) => {
                hints.push(match step {
                    NewStep::Folder => hint("Enter next", 3),
                    NewStep::Prompt => hint("Enter start", 3),
                });
                hints.push(if new.worktree {
                    hint("Tab no worktree", 1)
                } else {
                    hint("Tab new worktree", 1)
                });
                hints.push(hint("Esc back", 2));
            }
            (Some(Dialog::Confirm { what, .. }), _) => {
                hints.push(match what {
                    Confirm::Stop => hint("Enter stop", 2),
                    Confirm::Delete => hint("Enter delete", 2),
                });
                hints.push(hint("Esc back", 1));
            }
        }
        hints
    }

    /// Asks before `what` is done to the selected session.
    fn confirm(&mut self, what: Confirm) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let Some(session) = node.session.clone() else {
            return self.say("select the session that started it");
        };
        let refusal = match what {
            Confirm::Stop if !node.in_progress => Some("no turn is running"),
            Confirm::Delete if node.here => Some("this session is open here"),
            Confirm::Stop | Confirm::Delete => None,
        };
        if let Some(refusal) = refusal {
            return self.say(refusal);
        }
        let title = node.title.clone();
        self.dialog = Some(Dialog::Confirm {
            what,
            session,
            title,
        });
    }

    fn begin_message(&mut self) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let Some(session) = node.session.clone() else {
            return self.say("select the session that started it");
        };
        // A turn waiting on a request takes neither a steer nor a prompt.
        if node.state == SessionState::NeedsYou {
            return self.say("it waits for an answer first");
        }
        let text = LineEditor::new(self.drafts.remove(&session).unwrap_or_default());
        self.dialog = Some(Dialog::Message { session, text });
    }

    fn begin_rename(&mut self) {
        let Some(node) = self.selected_node() else {
            return;
        };
        let Some(session) = node.session.clone() else {
            return self.say("select the session that started it");
        };
        let text = LineEditor::new(node.title.clone());
        self.dialog = Some(Dialog::Rename { session, text });
    }

    fn begin_new(&mut self) {
        let new = self.new_draft.take().unwrap_or_else(|| {
            let folder = self
                .selected_node()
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
