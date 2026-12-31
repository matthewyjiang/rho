use rho_sdk::{
    DefaultSelection, HostChoice, HostInputRequest, HostInputResponse, HostQuestion, SelectionMode,
};
use tokio::sync::oneshot;

mod plan;
mod render;
mod timeout;

use plan::PlanView;
pub(in crate::tui) use plan::QuestionScroll;
pub(in crate::tui) use render::questionnaire_frame;

use super::paste_burst::{next_word_boundary, previous_word_boundary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QuestionnaireCancelReason {
    UserCancelled,
    UiUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum QuestionnaireReply {
    Answer(HostInputResponse),
    Cancelled(QuestionnaireCancelReason),
}

pub(super) struct QuestionnaireResponseChannel {
    reply_tx: Option<oneshot::Sender<QuestionnaireReply>>,
}

impl std::fmt::Debug for QuestionnaireResponseChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuestionnaireResponseChannel")
            .field("reply_pending", &self.reply_tx.is_some())
            .finish()
    }
}

impl QuestionnaireResponseChannel {
    pub(super) fn new(reply_tx: oneshot::Sender<QuestionnaireReply>) -> Self {
        Self {
            reply_tx: Some(reply_tx),
        }
    }

    fn send_response(&mut self, response: HostInputResponse) {
        if let Some(reply_tx) = self.reply_tx.take() {
            let _ = reply_tx.send(QuestionnaireReply::Answer(response));
        }
    }

    fn cancel(&mut self, reason: QuestionnaireCancelReason) {
        if let Some(reply_tx) = self.reply_tx.take() {
            let _ = reply_tx.send(QuestionnaireReply::Cancelled(reason));
        }
    }
}

impl Drop for QuestionnaireResponseChannel {
    fn drop(&mut self) {
        self.cancel(QuestionnaireCancelReason::UiUnavailable);
    }
}

#[derive(Debug)]
pub(super) struct QuestionAnswerRequest {
    pub(super) request: HostInputRequest,
    pub(super) response: QuestionnaireResponseChannel,
    pub(super) notice: Option<String>,
    /// The plan a plan approval asks about, as markdown.
    pub(super) plan: Option<String>,
    pub(super) attention: Attention,
}

/// Whose attention an open questionnaire asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Attention {
    /// The user's: the terminal is notified, and Herdr shows the wait.
    #[default]
    User,
    /// A session holds the question and answers it first (`held_by`);
    /// the user still may. The opener says which in the status line.
    Session,
}

#[derive(Debug)]
pub(super) struct QuestionnaireComposer {
    request: HostInputRequest,
    response: QuestionnaireResponseChannel,
    fields: Vec<QuestionnaireFieldState>,
    active_index: usize,
    timeout: Option<timeout::QuestionnaireTimer>,
    attention: Attention,
    plan: Option<PlanView>,
}

/// Pointer target painted by the questionnaire composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum QuestionnaireTarget {
    /// Tab chip for the question at this index.
    Question(usize),
    /// Choice row on the active question, including the trailing "other" row.
    Choice {
        index: usize,
        /// Whether a double click confirms the question like Enter. Multi-select
        /// rows toggle on every click, and the free-text row needs typing.
        confirms: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum QuestionnaireEnterAction {
    Advance,
    Submit,
}

#[derive(Debug)]
struct QuestionnaireFieldState {
    selection: FieldSelection,
    choice_cursor: usize,
    other_value: String,
    other_cursor: usize,
    prompt: plan::Preview,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FieldSelection {
    None,
    Single(usize),
    Multi { selected: Vec<usize>, other: bool },
    Other,
}

/// Confirm is a view of `SelectionMode::One` with yes/no choice values, not a
/// stored question kind.
pub(super) fn is_confirm(question: &HostQuestion) -> bool {
    question.selection() == SelectionMode::One
        && matches!(
            question.choices(),
            [yes, no]
                if yes.value().eq_ignore_ascii_case("yes")
                    && no.value().eq_ignore_ascii_case("no")
        )
}

fn request_title(request: &HostInputRequest) -> Option<&str> {
    let title = request.title();
    (!title.is_empty()).then_some(title)
}

fn choice_matches_default(choice: &HostChoice, default: &str) -> bool {
    choice.value().eq_ignore_ascii_case(default) || choice.label().eq_ignore_ascii_case(default)
}

impl QuestionnaireComposer {
    pub(super) fn new(request: HostInputRequest, response: QuestionnaireResponseChannel) -> Self {
        let fields = request
            .questions()
            .iter()
            .map(QuestionnaireFieldState::new)
            .collect::<Vec<_>>();
        Self {
            request,
            response,
            fields,
            active_index: 0,
            timeout: None,
            attention: Attention::User,
            plan: None,
        }
    }

    /// The questionnaire, as the approval of `plan` when there is one.
    pub(super) fn under(self, plan: Option<String>) -> Self {
        Self {
            plan: plan.map(PlanView::new),
            ..self
        }
    }

    /// Leave scrolling to the transcript when the preview fits.
    pub(super) fn scroll_preview(&mut self, scroll: QuestionScroll) -> bool {
        match &mut self.plan {
            Some(plan) => plan.scroll(scroll),
            None => self.fields[self.active_index].prompt.scroll(scroll),
        }
    }

    /// The questionnaire, asking for `attention`.
    pub(super) fn asking(self, attention: Attention) -> Self {
        Self { attention, ..self }
    }

    pub(super) fn attention(&self) -> Attention {
        self.attention
    }

    /// Whether the form holds answers the user gave, which closing it loses.
    pub(super) fn has_answers(&self) -> bool {
        let asked = self
            .request
            .questions()
            .iter()
            .map(QuestionnaireFieldState::new);
        !asked.zip(&self.fields).all(|(asked, field)| {
            asked.selection == field.selection && asked.other_value == field.other_value
        })
    }

    /// The questionnaire is the user's now, as when its starter's turn
    /// ended without answering it.
    pub(super) fn ask_user(&mut self) {
        self.attention = Attention::User;
    }

    fn active_question(&self) -> &HostQuestion {
        &self.request.questions()[self.active_index]
    }

    fn active_field(&self) -> &QuestionnaireFieldState {
        &self.fields[self.active_index]
    }

    fn active_field_mut(&mut self) -> &mut QuestionnaireFieldState {
        &mut self.fields[self.active_index]
    }

    fn active_char_len(&self) -> usize {
        self.active_field().char_len()
    }

    pub(super) fn move_to_previous_field(&mut self) {
        self.active_index = self.active_index.saturating_sub(1);
    }

    pub(super) fn move_to_next_field(&mut self) {
        self.active_index = (self.active_index + 1).min(self.fields.len().saturating_sub(1));
    }

    pub(super) fn move_active_choice_previous(&mut self) {
        let question = self.active_question().clone();
        self.active_field_mut().move_choice_previous(&question);
    }

    pub(super) fn move_active_choice_next(&mut self) {
        let question = self.active_question().clone();
        self.active_field_mut().move_choice_next(&question);
    }

    /// Move to the previous choice on the active question.
    ///
    /// Tab, Shift+Tab, and Enter change questions. Arrows stay on this one.
    pub(super) fn move_up(&mut self) {
        self.move_active_choice_previous();
    }

    /// Move to the next choice on the active question.
    ///
    /// Tab, Shift+Tab, and Enter change questions. Arrows stay on this one.
    pub(super) fn move_down(&mut self) {
        self.move_active_choice_next();
    }

    pub(super) fn toggle_active_choice(&mut self) {
        let question = self.active_question().clone();
        self.active_field_mut().toggle_highlighted(&question);
    }

    pub(super) fn clear_active_answer(&mut self) {
        let question = self.active_question().clone();
        *self.active_field_mut() = QuestionnaireFieldState::empty(&question);
    }

    pub(super) fn active_text_entry_active(&self) -> bool {
        self.active_field()
            .text_entry_active(self.active_question())
    }

    pub(super) fn accepts_paste_burst_char(&self, ch: char) -> bool {
        self.active_text_entry_active() || (ch != ' ' && self.active_question().permits_other())
    }

    pub(super) fn accepts_pending_paste_burst_enter(&self) -> bool {
        self.active_text_entry_active() || self.active_question().permits_other()
    }

    pub(super) fn insert_char(&mut self, ch: char) -> bool {
        if !self.active_text_entry_active() && !self.activate_other_for_typing() {
            return false;
        }
        self.pause_timeout();
        self.active_field_mut().insert_char(ch);
        true
    }

    pub(super) fn insert_text(&mut self, text: &str) -> bool {
        if !self.active_text_entry_active() && !self.activate_other_for_typing() {
            return false;
        }
        self.pause_timeout();
        self.active_field_mut().insert_text(text);
        true
    }

    pub(super) fn backspace(&mut self) {
        if self.active_text_entry_active() {
            self.active_field_mut().backspace();
        }
    }

    pub(super) fn delete(&mut self) {
        if self.active_text_entry_active() {
            self.active_field_mut().delete();
        }
    }

    pub(super) fn delete_previous_word(&mut self) {
        if !self.active_text_entry_active() {
            return;
        }
        let field = self.active_field_mut();
        let new_cursor = previous_word_boundary(&field.other_value, field.other_cursor);
        let start = field.byte_index(new_cursor);
        let end = field.byte_index(field.other_cursor);
        field.other_value.replace_range(start..end, "");
        field.other_cursor = new_cursor;
    }

    pub(super) fn move_text_cursor_previous_word(&mut self) {
        if self.active_text_entry_active() {
            let field = self.active_field_mut();
            field.other_cursor = previous_word_boundary(&field.other_value, field.other_cursor);
        }
    }

    pub(super) fn move_text_cursor_next_word(&mut self) {
        if self.active_text_entry_active() {
            let field = self.active_field_mut();
            field.other_cursor = next_word_boundary(&field.other_value, field.other_cursor);
        }
    }

    pub(super) fn move_cursor_left(&mut self) {
        if self.active_text_entry_active() {
            self.active_field_mut().other_cursor =
                self.active_field().other_cursor.saturating_sub(1);
        } else {
            self.move_active_choice_previous();
        }
    }

    pub(super) fn move_cursor_right(&mut self) {
        if self.active_text_entry_active() {
            let char_len = self.active_char_len();
            let field = self.active_field_mut();
            field.other_cursor = (field.other_cursor + 1).min(char_len);
        } else {
            self.move_active_choice_next();
        }
    }

    pub(super) fn move_cursor_home(&mut self) {
        if self.active_text_entry_active() {
            self.active_field_mut().other_cursor = 0;
        }
    }

    pub(super) fn move_cursor_end(&mut self) {
        if self.active_text_entry_active() {
            let char_len = self.active_char_len();
            self.active_field_mut().other_cursor = char_len;
        }
    }

    /// Show the question behind a clicked tab chip.
    pub(super) fn focus_question(&mut self, index: usize) {
        self.active_index = index.min(self.fields.len().saturating_sub(1));
    }

    /// Point at a clicked choice the way arrows do, then mark it: single-select
    /// questions select it, multi-select questions toggle it. Clicking the
    /// free-text row while it is already on only focuses its input.
    pub(super) fn click_choice(&mut self, index: usize) {
        let question = self.active_question().clone();
        let field = self.active_field_mut();
        field.choice_cursor = index.min(choice_count(&question).saturating_sub(1));
        match &field.selection {
            FieldSelection::Multi { other: true, .. } if field.text_entry_active(&question) => {}
            FieldSelection::Multi { .. } => field.toggle_highlighted(&question),
            FieldSelection::None | FieldSelection::Single(_) | FieldSelection::Other => {
                field.select_highlighted_for_single(&question);
            }
        }
    }

    /// Whether this question has a use for `text`: a field for it, or a
    /// space, which marks the highlighted choice.
    pub(super) fn takes_text(&self, text: &str) -> bool {
        self.active_text_entry_active() || self.active_question().permits_other() || text == " "
    }

    pub(super) fn on_first_question(&self) -> bool {
        self.active_index == 0
    }

    pub(super) fn on_last_question(&self) -> bool {
        self.active_index + 1 >= self.fields.len()
    }

    pub(super) fn confirm_active_question(&mut self) -> QuestionnaireEnterAction {
        let question = self.active_question().clone();
        if question.selection() != SelectionMode::Many {
            self.active_field_mut().toggle_highlighted(&question);
        }
        if self.on_last_question() {
            QuestionnaireEnterAction::Submit
        } else {
            self.move_to_next_field();
            QuestionnaireEnterAction::Advance
        }
    }

    pub(super) fn submit(&mut self) -> Result<SubmittedQuestionnaire, String> {
        let response = match questionnaire_answers(self) {
            Ok(response) => response,
            Err((index, error)) => {
                // Jump to the offending question so the user sees what the
                // status message refers to.
                self.active_index = index;
                return Err(format!("question {}: {error}", index + 1));
            }
        };
        let display = self.submitted_entry(&response);
        self.response.send_response(response);
        Ok(SubmittedQuestionnaire { display })
    }

    /// The answers as the transcript shows them, each after its question.
    /// A plan approval's say enough alone, under its title.
    fn submitted_entry(&self, response: &HostInputResponse) -> String {
        let answers = self.request.questions().iter().filter_map(|question| {
            let values = response.answers().get(question.id())?;
            let answer = questionnaire_answer_display(question, values);
            Some(if self.plan.is_some() {
                answer
            } else {
                format!("{} → {answer}", question.prompt())
            })
        });
        let titled = self.plan.is_some() || self.fields.len() > 1;
        let title = request_title(&self.request).filter(|_| titled);
        title
            .map(str::to_owned)
            .into_iter()
            .chain(answers)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn cancel_by_user(&mut self) {
        self.response
            .cancel(QuestionnaireCancelReason::UserCancelled);
    }

    fn activate_other_for_typing(&mut self) -> bool {
        let question = self.active_question().clone();
        if !question.permits_other() {
            return false;
        }
        match &mut self.active_field_mut().selection {
            FieldSelection::Other => true,
            FieldSelection::None | FieldSelection::Single(_) => {
                let field = self.active_field_mut();
                field.selection = FieldSelection::Other;
                field.choice_cursor = question.choices().len();
                true
            }
            FieldSelection::Multi { .. } => {
                let field = self.active_field_mut();
                if let FieldSelection::Multi { other, .. } = &mut field.selection {
                    *other = true;
                }
                field.choice_cursor = question.choices().len();
                true
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SubmittedQuestionnaire {
    pub(super) display: String,
}

impl QuestionnaireFieldState {
    fn empty(question: &HostQuestion) -> Self {
        let selection = match question.selection() {
            SelectionMode::Many => FieldSelection::Multi {
                selected: Vec::new(),
                other: false,
            },
            _ => FieldSelection::None,
        };
        Self {
            selection,
            choice_cursor: 0,
            other_value: String::new(),
            other_cursor: 0,
            prompt: plan::Preview::default(),
        }
    }

    fn new(question: &HostQuestion) -> Self {
        let (selection, choice_cursor, other_value) = match question.selection() {
            SelectionMode::Many => default_multi_selection(question),
            _ if is_confirm(question) => default_confirm_selection(question),
            _ => default_choice_selection(question),
        };
        let other_cursor = other_value.chars().count();
        Self {
            selection,
            choice_cursor,
            other_value,
            other_cursor,
            prompt: plan::Preview::default(),
        }
    }

    fn char_len(&self) -> usize {
        self.other_value.chars().count()
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.other_value
            .char_indices()
            .nth(char_index)
            .map(|(index, _)| index)
            .unwrap_or(self.other_value.len())
    }

    pub(super) fn insert_char(&mut self, ch: char) {
        let byte_index = self.byte_index(self.other_cursor);
        self.other_value.insert(byte_index, ch);
        self.other_cursor += 1;
    }

    pub(super) fn insert_text(&mut self, text: &str) {
        let byte_index = self.byte_index(self.other_cursor);
        self.other_value.insert_str(byte_index, text);
        self.other_cursor += text.chars().count();
    }

    pub(super) fn backspace(&mut self) {
        if self.other_cursor == 0 {
            return;
        }
        let start = self.byte_index(self.other_cursor - 1);
        let end = self.byte_index(self.other_cursor);
        self.other_value.replace_range(start..end, "");
        self.other_cursor -= 1;
    }

    pub(super) fn delete(&mut self) {
        if self.other_cursor >= self.char_len() {
            return;
        }
        let start = self.byte_index(self.other_cursor);
        let end = self.byte_index(self.other_cursor + 1);
        self.other_value.replace_range(start..end, "");
    }

    fn text_entry_active(&self, question: &HostQuestion) -> bool {
        match &self.selection {
            FieldSelection::Other => true,
            FieldSelection::None | FieldSelection::Single(_) => false,
            FieldSelection::Multi { other, .. } => {
                *other && self.choice_cursor == question.choices().len()
            }
        }
    }

    fn move_choice_previous(&mut self, question: &HostQuestion) {
        let count = choice_count(question);
        if count == 0 {
            return;
        }
        self.choice_cursor = self.choice_cursor.saturating_sub(1);
        self.select_highlighted_for_single(question);
    }

    fn move_choice_next(&mut self, question: &HostQuestion) {
        let count = choice_count(question);
        if count == 0 {
            return;
        }
        self.choice_cursor = (self.choice_cursor + 1).min(count.saturating_sub(1));
        self.select_highlighted_for_single(question);
    }

    fn toggle_highlighted(&mut self, question: &HostQuestion) {
        match &mut self.selection {
            FieldSelection::None | FieldSelection::Single(_) => {
                if question.permits_other() && self.choice_cursor == question.choices().len() {
                    self.selection = FieldSelection::Other;
                } else {
                    self.selection = FieldSelection::Single(
                        self.choice_cursor
                            .min(choice_count(question).saturating_sub(1)),
                    );
                }
            }
            FieldSelection::Multi { selected, other } => {
                if question.permits_other() && self.choice_cursor == question.choices().len() {
                    *other = !*other;
                } else {
                    let cursor = self
                        .choice_cursor
                        .min(question.choices().len().saturating_sub(1));
                    if selected.contains(&cursor) {
                        selected.retain(|index| *index != cursor);
                    } else {
                        selected.push(cursor);
                        selected.sort_unstable();
                        selected.dedup();
                    }
                }
            }
            FieldSelection::Other => {
                if self.choice_cursor < question.choices().len() {
                    self.selection = FieldSelection::Single(self.choice_cursor);
                }
            }
        }
    }

    fn select_highlighted_for_single(&mut self, question: &HostQuestion) {
        match &mut self.selection {
            FieldSelection::None | FieldSelection::Single(_) => {
                if question.permits_other() && self.choice_cursor == question.choices().len() {
                    self.selection = FieldSelection::Other;
                } else {
                    self.selection = FieldSelection::Single(
                        self.choice_cursor
                            .min(choice_count(question).saturating_sub(1)),
                    );
                }
            }
            FieldSelection::Other if self.choice_cursor < question.choices().len() => {
                self.selection = FieldSelection::Single(self.choice_cursor);
            }
            FieldSelection::Multi { .. } | FieldSelection::Other => {}
        }
    }
}

fn default_choice_selection(question: &HostQuestion) -> (FieldSelection, usize, String) {
    let Some(default) = question.default_value().map(questionnaire_default_string) else {
        return (FieldSelection::None, 0, String::new());
    };
    if let Some(index) = question
        .choices()
        .iter()
        .position(|choice| choice_matches_default(choice, &default))
    {
        let selection = match question.default_selection() {
            DefaultSelection::Selected => FieldSelection::Single(index),
            _ => FieldSelection::None,
        };
        return (selection, index, String::new());
    }
    if question.permits_other() {
        let selection = match question.default_selection() {
            DefaultSelection::Selected => FieldSelection::Other,
            _ => FieldSelection::None,
        };
        return (selection, question.choices().len(), default);
    }
    (FieldSelection::None, 0, String::new())
}

fn default_multi_selection(question: &HostQuestion) -> (FieldSelection, usize, String) {
    let mut selected = Vec::new();
    let mut other_values = Vec::new();
    for value in question
        .default_value()
        .map(questionnaire_default_strings)
        .unwrap_or_default()
    {
        if let Some(index) = question
            .choices()
            .iter()
            .position(|choice| choice_matches_default(choice, &value))
        {
            selected.push(index);
        } else if question.permits_other() {
            other_values.push(value);
        }
    }
    selected.sort_unstable();
    selected.dedup();
    let other = !other_values.is_empty();
    let preselect = matches!(question.default_selection(), DefaultSelection::Selected);
    let choice_cursor = selected
        .first()
        .copied()
        .or_else(|| other.then_some(question.choices().len()))
        .unwrap_or(0);
    (
        FieldSelection::Multi {
            selected: if preselect { selected } else { Vec::new() },
            other: preselect && other,
        },
        choice_cursor,
        // Keep custom default text for focused display even when Other is not
        // selected yet. Answer normalization only emits it when `other` is true.
        other_values.join(", "),
    )
}

fn default_confirm_selection(question: &HostQuestion) -> (FieldSelection, usize, String) {
    let default = question
        .default_value()
        .map(questionnaire_default_string)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let index = match default.as_str() {
        "yes" | "y" | "true" => 0,
        "no" | "n" | "false" => 1,
        _ => return (FieldSelection::None, 0, String::new()),
    };
    let selection = match question.default_selection() {
        DefaultSelection::Selected => FieldSelection::Single(index),
        _ => FieldSelection::None,
    };
    (selection, index, String::new())
}

fn questionnaire_default_strings(default: &serde_json::Value) -> Vec<String> {
    match default {
        serde_json::Value::Array(values) => values
            .iter()
            .map(questionnaire_default_string)
            .filter(|value| !value.is_empty())
            .collect(),
        value => {
            let value = questionnaire_default_string(value);
            if value.is_empty() {
                Vec::new()
            } else {
                vec![value]
            }
        }
    }
}

fn questionnaire_default_string(default: &serde_json::Value) -> String {
    match default {
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Bool(value) => value.to_string(),
        serde_json::Value::Number(value) => value.to_string(),
        serde_json::Value::Null => String::new(),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => default.to_string(),
    }
}

pub(super) fn choice_is_focused_default(question: &HostQuestion, choice_index: usize) -> bool {
    if !matches!(question.default_selection(), DefaultSelection::Focused) {
        return false;
    }
    if is_confirm(question) {
        return match question
            .default_value()
            .map(questionnaire_default_string)
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "yes" | "y" | "true" => choice_index == 0,
            "no" | "n" | "false" => choice_index == 1,
            _ => false,
        };
    }
    let defaults = question
        .default_value()
        .map(questionnaire_default_strings)
        .unwrap_or_default();
    let is_other = question.permits_other() && choice_index == question.choices().len();
    if is_other {
        return defaults.iter().any(|value| {
            !question
                .choices()
                .iter()
                .any(|choice| choice_matches_default(choice, value))
        });
    }
    let Some(choice) = question.choices().get(choice_index) else {
        return false;
    };
    defaults
        .iter()
        .any(|value| choice_matches_default(choice, value))
}

fn choice_count(question: &HostQuestion) -> usize {
    if is_confirm(question) {
        2
    } else {
        question.choices().len() + usize::from(question.permits_other())
    }
}

pub(super) fn questionnaire_answers(
    questionnaire: &QuestionnaireComposer,
) -> Result<HostInputResponse, (usize, String)> {
    questionnaire
        .request
        .questions()
        .iter()
        .zip(questionnaire.fields.iter())
        .enumerate()
        .try_fold(
            HostInputResponse::new(),
            |response, (index, (question, field))| {
                let answers = normalize_questionnaire_answer(question, field)
                    .map_err(|error| (index, error))?;
                Ok(if !question.is_required() && answers.is_empty() {
                    response
                } else {
                    response.answer(question.id(), answers)
                })
            },
        )
}

fn normalize_questionnaire_answer(
    question: &HostQuestion,
    field: &QuestionnaireFieldState,
) -> Result<Vec<String>, String> {
    if is_confirm(question) {
        return match field.selection {
            FieldSelection::Single(index @ 0..=1) => Ok(vec![question
                .choices()
                .get(index)
                .map_or(if index == 0 { "yes" } else { "no" }, |choice| {
                    choice.value()
                })
                .to_string()]),
            FieldSelection::None if !question.is_required() => Ok(Vec::new()),
            FieldSelection::None
            | FieldSelection::Single(_)
            | FieldSelection::Multi { .. }
            | FieldSelection::Other => Err("answer is not selected".into()),
        };
    }
    match question.selection() {
        SelectionMode::Many => match &field.selection {
            FieldSelection::Multi { selected, other } => {
                let mut answers = selected
                    .iter()
                    .filter_map(|index| question.choices().get(*index))
                    .map(|choice| choice.value().to_string())
                    .collect::<Vec<_>>();
                if *other {
                    let other_answer = normalize_text_answer(question, &field.other_value)?;
                    if !other_answer.is_empty() {
                        answers.push(other_answer);
                    }
                }
                if answers.is_empty() && question.is_required() {
                    return Err("select at least one answer".into());
                }
                Ok(answers)
            }
            FieldSelection::None | FieldSelection::Single(_) | FieldSelection::Other => {
                Err("answer is not selected".into())
            }
        },
        _ => match &field.selection {
            FieldSelection::Single(index) => question
                .choices()
                .get(*index)
                .map(|choice| vec![choice.value().to_string()])
                .ok_or_else(|| "answer is not selected".into()),
            FieldSelection::Other => {
                let answer = normalize_text_answer(question, &field.other_value)?;
                Ok(if answer.is_empty() {
                    Vec::new()
                } else {
                    vec![answer]
                })
            }
            FieldSelection::None if !question.is_required() => Ok(Vec::new()),
            FieldSelection::None | FieldSelection::Multi { .. } => {
                Err("answer is not selected".into())
            }
        },
    }
}

fn normalize_text_answer(question: &HostQuestion, value: &str) -> Result<String, String> {
    let answer = value.trim().to_string();
    if answer.is_empty() && question.is_required() {
        Err("answer cannot be empty".into())
    } else {
        Ok(answer)
    }
}

fn questionnaire_answer_display(question: &HostQuestion, values: &[String]) -> String {
    values
        .iter()
        .map(|value| {
            question
                .choices()
                .iter()
                .find(|choice| choice.value() == value)
                .map_or(value.as_str(), HostChoice::label)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn questionnaire_notice_text(request: &HostInputRequest) -> String {
    match (request_title(request), request.questions()) {
        (Some(title), _) => format!("agent asks: {title}"),
        (None, [question]) => format!("agent asks: {}", question.prompt()),
        (None, questions) => format!("agent asks {} questions", questions.len()),
    }
}

#[cfg(test)]
#[path = "questionnaire_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "questionnaire_response_tests.rs"]
mod response_tests;
