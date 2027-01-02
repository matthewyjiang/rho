use crate::tui::{
    line_editor::LineEditor, line_editor_view::EditorWindow, masked_input::apply_masked_key,
    InlineChoice, InlineChoiceOption, UiPicker,
};
use crossterm::event::{KeyCode, KeyEvent};
use rho_protocol::{
    ClientEnvironment, ProviderSetupParams, SetupField, SetupInput, SetupKey, SetupKeyInput,
    SetupKeyScope, SetupMethod,
};
use std::{collections::BTreeMap, fmt};
use zeroize::Zeroize;

#[derive(Clone)]
pub(in crate::tui) struct Form {
    pub(super) method: SetupMethod,
    pub(super) title: String,
    pub(super) editors: BTreeMap<String, LineEditor>,
    pub(super) secret: LineEditor,
    pub(super) clear: bool,
    pub(super) error: Option<(Option<String>, String)>,
    /// The model to name, and why there is no list of them.
    pub(super) manual: Option<(LineEditor, String)>,
    /// The picker it was opened from, where Esc goes back to.
    pub(in crate::tui) parent: Option<Box<UiPicker>>,
}

impl fmt::Debug for Form {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderForm").finish_non_exhaustive()
    }
}
impl Drop for Form {
    fn drop(&mut self) {
        self.secret.value.zeroize();
    }
}

impl Form {
    pub(super) fn new(method: SetupMethod, title: String) -> Self {
        let editors = method
            .fields
            .iter()
            .filter_map(|field| {
                let value = field.input.default_value().unwrap_or_default();
                (!matches!(field.input, SetupInput::Key(_)))
                    .then(|| (field.id.clone(), LineEditor::new(value)))
            })
            .collect();
        Self {
            method,
            title,
            editors,
            secret: LineEditor::new(""),
            clear: false,
            error: None,
            manual: None,
            parent: None,
        }
    }

    pub(super) fn field(&self, id: &str) -> Option<&SetupField> {
        self.method.fields.iter().find(|f| f.id == id)
    }

    pub(super) fn secret_field(&self, id: &str) -> bool {
        self.field(id)
            .is_some_and(|field| matches!(field.input, SetupInput::Key(_)))
    }

    /// Whether typing edits row `id`, rather than picks or presses it.
    pub(in crate::tui) fn edits_text(&self, id: &str) -> bool {
        match self.field(id).map(|field| &field.input) {
            Some(SetupInput::Key(key)) => key.state != SetupKey::Environment,
            Some(SetupInput::Choice { .. }) => false,
            Some(_) => true,
            None => id == "model",
        }
    }

    /// Keeps what part of field `id` was painted, so moving the caret inside
    /// it does not shift the text.
    pub(in crate::tui) fn retain_window(&mut self, id: &str, window: EditorWindow) {
        if self.secret_field(id) {
            self.secret.retain_window(window);
        } else if let Some(editor) = self
            .editors
            .get_mut(id)
            .or(self.manual.as_mut().map(|(editor, _)| editor))
        {
            editor.retain_window(window);
        }
    }

    /// The saved key, while the daemon has one this form may change.
    fn saved_key(&self) -> Option<&SetupKeyInput> {
        self.method
            .key()
            .filter(|key| key.state == SetupKey::Stored)
    }

    /// Whether the address typed is one the saved key must not go to.
    pub(super) fn moved(&self) -> bool {
        let saved = self.field("address").and_then(|f| f.input.default_value());
        self.saved_key()
            .zip(saved)
            .zip(self.editors.get("address"))
            .is_some_and(|((key, saved), now)| !key.scope.keeps(saved, now.value.trim()))
    }

    pub(super) fn retained(&self) -> bool {
        self.saved_key().is_some() && !self.clear && !self.moved()
    }

    /// Whether the saved key can be removed here, as one kept for an exact
    /// address can't.
    pub(super) fn removable(&self) -> bool {
        self.saved_key()
            .is_some_and(|key| key.scope == SetupKeyScope::Server)
    }

    pub(super) fn choice(&self) -> InlineChoice {
        let row = |id: &str, label: &str| InlineChoiceOption::without_shortcut(id, label);
        let mut rows = if self.manual.is_some() {
            vec![row("model", "Model name")]
        } else {
            let mut rows = Vec::new();
            for field in &self.method.fields {
                rows.push(row(&field.id, &field.label));
                if matches!(field.input, SetupInput::Key(_))
                    && !field.required
                    && self.removable()
                    && self.retained()
                {
                    rows.push(row("clear", "Clear key"));
                }
            }
            rows
        };
        let action = if self.manual.is_some() {
            "Save anyway"
        } else if self.method.kind == rho_protocol::SetupKind::Login {
            "Sign in"
        } else if self.method.edit {
            "Save"
        } else {
            "Save and connect"
        };
        rows.push(row("save", action));
        let mut choice = InlineChoice::new(&self.title, "", rows)
            .expect("a provider form always has a submit action");
        if let Some((Some(id), _)) = &self.error {
            if let Some(index) = choice.options.iter().position(|o| o.value == *id) {
                choice.focus_option(index);
            }
        }
        choice
    }

    fn edit(&mut self, id: &str, apply: impl FnOnce(&mut LineEditor)) {
        if self.secret_field(id) {
            if self.edits_text(id) {
                apply(&mut self.secret);
            }
        } else if let Some(editor) = self.editors.get_mut(id) {
            let before = (id == "address").then(|| editor.value.clone());
            apply(editor);
            if before.is_some_and(|address| address != editor.value) {
                self.secret.value.zeroize();
                self.secret.cursor = 0;
            }
        } else if let Some((editor, _)) = &mut self.manual {
            apply(editor);
        }
        self.error = None;
    }

    pub(in crate::tui) fn paste(&mut self, choice: &mut InlineChoice, text: &str) {
        let id = choice.selected_value().to_owned();
        if matches!(
            self.field(&id).map(|f| &f.input),
            Some(SetupInput::Choice { .. })
        ) {
            return;
        }
        self.edit(&id, |editor| editor.insert_text(text.trim()));
        self.refocus(choice, &id);
    }

    fn refocus(&self, choice: &mut InlineChoice, id: &str) {
        *choice = self.choice();
        if let Some(index) = choice.options.iter().position(|o| o.value == id) {
            choice.focus_option(index);
        }
    }

    pub(in crate::tui) fn key(&mut self, choice: &mut InlineChoice, key: KeyEvent) -> bool {
        let id = choice.selected_value().to_owned();
        if matches!(key.code, KeyCode::Esc | KeyCode::Up | KeyCode::Down) {
            return false;
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            choice.handle_key(KeyEvent::from(if key.code == KeyCode::Tab {
                KeyCode::Down
            } else {
                KeyCode::Up
            }));
            return true;
        }
        if id == "save" || id == "clear" {
            return false;
        }
        if let Some(SetupInput::Choice { options, .. }) = self.field(&id).map(|field| &field.input)
        {
            if matches!(
                key.code,
                KeyCode::Enter | KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')
            ) && !options.is_empty()
            {
                let current = options
                    .iter()
                    .position(|o| o.value == self.editors[&id].value)
                    .unwrap_or_default();
                let next = (current
                    + if key.code == KeyCode::Left {
                        options.len() - 1
                    } else {
                        1
                    })
                    % options.len();
                self.editors
                    .insert(id, LineEditor::new(options[next].value.clone()));
            }
            return true;
        }
        if key.code == KeyCode::Enter {
            return false;
        }
        self.edit(&id, |editor| {
            apply_masked_key(editor, key);
        });
        self.refocus(choice, &id);
        true
    }

    /// A new name has no key state until the daemon looks up that account.
    pub(in crate::tui) fn needs_store_check(&self) -> bool {
        self.method
            .store
            .as_ref()
            .is_some_and(|store| store.selected_by == rho_protocol::StoreSelectedBy::Default)
            && (self.writes_key()
                || self.method.provider.is_none()
                || self
                    .method
                    .key()
                    .is_some_and(|key| key.state == SetupKey::Unavailable))
    }

    pub(in crate::tui) fn writes_key(&self) -> bool {
        !self.secret.value.is_empty() || self.clear || (self.removable() && self.moved())
    }

    pub(super) fn params(&self) -> ProviderSetupParams {
        let values = self
            .editors
            .iter()
            .map(|(id, editor)| (id.clone(), editor.value.trim().to_owned()))
            .collect();
        let mut params =
            ProviderSetupParams::new(&self.method, values, ClientEnvironment::of_this_process());
        if self.writes_key() {
            params.key = Some(self.secret.value.clone());
        }
        params.model = self
            .manual
            .as_ref()
            .map(|(editor, _)| editor.value.trim().to_owned());
        params
    }
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
