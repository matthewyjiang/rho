use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{backend::Backend, Terminal};

use super::{
    composer_pointer::ChoiceClick,
    questionnaire::{
        Attention, QuestionScroll, QuestionnaireComposer, QuestionnaireEnterAction,
        QuestionnaireTarget,
    },
    questionnaire_notice_text, App, ComposerMode, Entry, QuestionAnswerRequest, UserWait,
};

impl App {
    /// Pauses the open form's countdown on the pointer. Keys and pastes do
    /// once they are known to be the form's
    /// ([`App::settle_request_key`], [`App::settle_request_paste`]).
    pub(super) fn observe_questionnaire_input(&mut self, event: &crossterm::event::Event) {
        if matches!(
            event,
            crossterm::event::Event::Key(_) | crossterm::event::Event::Paste(_)
        ) {
            return;
        }
        if let Some(questionnaire) = self.questionnaire_mut() {
            questionnaire.observe_input(event);
        }
    }

    pub(super) fn questionnaire_timeout_running(&self) -> bool {
        matches!(self.input_ui.request_or_composer(), ComposerMode::Questionnaire(questionnaire) if questionnaire.timeout_running())
    }

    /// Whether the person touched the open form's countdown.
    pub(super) fn questionnaire_timeout_paused(&self) -> bool {
        matches!(self.input_ui.request_or_composer(), ComposerMode::Questionnaire(questionnaire) if questionnaire.timeout_paused())
    }

    /// Questionnaires own editing, but allow read-only transcript inspection
    /// in both idle and running turns. Never route through the full composer
    /// handler here: it can queue input, paste, or change model state.
    pub(super) fn handle_questionnaire_transcript_key<B: Backend>(
        &mut self,
        key: KeyEvent,
        terminal: &mut Terminal<B>,
    ) -> anyhow::Result<bool> {
        if !matches!(self.input_ui.composer(), ComposerMode::Questionnaire(_))
            || !self
                .info
                .runtime
                .keybindings
                .toggle_tool_output
                .matches(key)
        {
            return Ok(false);
        }
        self.toggle_latest_tool_output(terminal)?;
        self.input_ui.clear_paste_burst();
        self.ctrl_c_streak = 0;
        Ok(true)
    }

    /// `PgUp` and `PgDn` scroll a long prompt or plan.
    pub(super) fn handle_questionnaire_scroll_key(&mut self, key: KeyEvent) -> bool {
        let pages = match key.code {
            KeyCode::PageUp => -1,
            KeyCode::PageDown => 1,
            _ => return false,
        };
        let scrolled = self
            .questionnaire_mut()
            .is_some_and(|form| form.scroll_preview(QuestionScroll::Pages(pages)));
        if scrolled {
            self.ctrl_c_streak = 0;
        }
        scrolled
    }

    pub(super) fn handle_questionnaire_key(&mut self, key: KeyEvent) -> anyhow::Result<bool> {
        if !matches!(self.input_ui.composer(), ComposerMode::Questionnaire(_)) {
            return Ok(false);
        }

        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('c')) => {
                if self.ctrl_c_streak == 0 {
                    if let Some(questionnaire) = self.questionnaire_mut() {
                        questionnaire.clear_active_answer();
                    }
                    self.set_status("answer cleared; press Ctrl+C again to dismiss");
                    self.ctrl_c_streak = 1;
                } else {
                    self.dismiss_questionnaire();
                }
            }
            (KeyModifiers::ALT, KeyCode::Up) | (_, KeyCode::BackTab) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_to_previous_field();
                }
                self.ctrl_c_streak = 0;
            }
            (KeyModifiers::ALT, KeyCode::Down) | (_, KeyCode::Tab) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_to_next_field();
                }
                self.ctrl_c_streak = 0;
            }
            (KeyModifiers::ALT, KeyCode::Backspace) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.delete_previous_word();
                }
                self.ctrl_c_streak = 0;
            }
            (KeyModifiers::NONE, KeyCode::Enter) => {
                let action = match self.questionnaire_mut() {
                    Some(questionnaire) => questionnaire.confirm_active_question(),
                    None => unreachable!("questionnaire mode checked before key handling"),
                };
                match action {
                    QuestionnaireEnterAction::Advance => {}
                    QuestionnaireEnterAction::Submit => self.submit_questionnaire_answer(),
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Up) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_up();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Down) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_down();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Backspace) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.backspace();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Delete) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.delete();
                }
                self.ctrl_c_streak = 0;
            }
            (KeyModifiers::ALT, KeyCode::Left) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_text_cursor_previous_word();
                }
                self.ctrl_c_streak = 0;
            }
            (KeyModifiers::ALT, KeyCode::Right) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_text_cursor_next_word();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Left) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_cursor_left();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Right) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_cursor_right();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Home) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_cursor_home();
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::End) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.move_cursor_end();
                }
                self.ctrl_c_streak = 0;
            }
            _ if self.info.runtime.keybindings.insert_newline.matches(key)
                || self.info.runtime.keybindings.queue_prompt_matches(key) =>
            {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.insert_char('\n');
                }
                self.ctrl_c_streak = 0;
            }
            (modifiers, KeyCode::Enter) if modifiers.contains(KeyModifiers::SHIFT) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.insert_char('\n');
                }
                self.ctrl_c_streak = 0;
            }
            (_, KeyCode::Char(' ')) => {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    if questionnaire.active_text_entry_active() {
                        questionnaire.insert_char(' ');
                    } else {
                        questionnaire.toggle_active_choice();
                    }
                }
                self.ctrl_c_streak = 0;
            }
            (modifiers, KeyCode::Char(ch))
                if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(questionnaire) = self.questionnaire_mut() {
                    questionnaire.insert_char(ch);
                }
                self.ctrl_c_streak = 0;
            }
            _ => {
                self.ctrl_c_streak = 0;
            }
        }
        self.input_ui.clear_paste_burst();
        Ok(true)
    }

    /// Applies a click on a tab chip or choice row. A double click confirms
    /// like Enter: it advances, or submits on the last question.
    pub(super) fn click_questionnaire(&mut self, target: QuestionnaireTarget, click: ChoiceClick) {
        let Some(questionnaire) = self.questionnaire_mut() else {
            return;
        };
        let action = match target {
            QuestionnaireTarget::Question(index) => {
                questionnaire.focus_question(index);
                None
            }
            QuestionnaireTarget::Choice { index, .. } => {
                questionnaire.click_choice(index);
                match click {
                    ChoiceClick::Single => None,
                    ChoiceClick::Double => Some(questionnaire.confirm_active_question()),
                }
            }
        };
        match action {
            None | Some(QuestionnaireEnterAction::Advance) => {}
            Some(QuestionnaireEnterAction::Submit) => self.submit_questionnaire_answer(),
        }
    }

    fn questionnaire_mut(&mut self) -> Option<&mut QuestionnaireComposer> {
        match self.input_ui.composer_mut() {
            ComposerMode::Questionnaire(questionnaire) => Some(questionnaire),
            _ => None,
        }
    }

    fn submit_questionnaire_answer(&mut self) {
        let Some(questionnaire) = self.questionnaire_mut() else {
            return;
        };
        match questionnaire.submit() {
            Ok(submitted) => {
                self.close_request();
                self.set_status("answers submitted");
                // Its own card shows them, too, once the agent has them,
                // except in zen mode, which hides it.
                let on_card = self.shown_questions_have_card() && !self.info.runtime.is_zen();
                if !on_card && !submitted.display.is_empty() {
                    self.insert_entry(&Entry::User(submitted.display));
                }
            }
            Err(error) => self.set_status(error),
        }
    }

    /// Closes the form for good without an answer, which the agent is told.
    fn dismiss_questionnaire(&mut self) {
        let Some(questionnaire) = self.questionnaire_mut() else {
            return;
        };
        questionnaire.cancel_by_user();
        self.close_request();
        self.ctrl_c_streak = 0;
        self.set_status("question dismissed");
    }

    /// Closes the questionnaire unanswered, as when its request closed
    /// elsewhere.
    pub(super) fn withdraw_questionnaire(&mut self) {
        if matches!(
            self.input_ui.request_or_composer(),
            ComposerMode::Questionnaire(_)
        ) {
            self.close_request();
        }
    }

    /// Asks the user for the open questionnaire its starter was given, once
    /// it is theirs again: the status, the terminal and Herdr say so.
    pub(super) async fn ask_user_for_questionnaire(&mut self) {
        let ComposerMode::Questionnaire(questionnaire) = self.input_ui.request_or_composer_mut()
        else {
            return;
        };
        if questionnaire.attention() == Attention::User {
            return;
        }
        questionnaire.ask_user();
        self.set_status(UserWait::Questionnaire.message());
        self.wait_for_user(UserWait::Questionnaire).await;
    }

    pub(super) async fn open_questionnaire(
        &mut self,
        request: QuestionAnswerRequest,
    ) -> std::io::Result<()> {
        self.chat.finish_streams();
        let notice = request
            .notice
            .unwrap_or_else(|| questionnaire_notice_text(&request.request));
        self.insert_entry(&Entry::Notice(notice));
        let composer = QuestionnaireComposer::new(request.request, request.response)
            .asking(request.attention)
            .under(request.plan);
        self.open_request(ComposerMode::Questionnaire(composer));
        match request.attention {
            Attention::User => {
                self.set_status(UserWait::Questionnaire.message());
                self.wait_for_user(UserWait::Questionnaire).await;
            }
            // Its opener names the session in the status line.
            Attention::Session => {}
        }
        Ok(())
    }
}
