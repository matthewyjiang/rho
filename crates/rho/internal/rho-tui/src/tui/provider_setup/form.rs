use crate::tui::{
    line_editor::LineEditor, line_editor_view::EditorWindow, masked_input::apply_masked_key,
    InlineChoice, InlineChoiceOption, UiPicker,
};
use crossterm::event::{KeyCode, KeyEvent};
use rho_protocol::{
    ClientEnvironment, ProviderSetupParams, SetupField, SetupInput, SetupKey, SetupMethod,
};
use std::{collections::BTreeMap, fmt};
use url::Url;
use zeroize::Zeroize;

#[derive(Clone)]
pub(in crate::tui) struct Form {
    pub(super) layout: crate::tui::provider_form::ProviderForm,
    pub(super) method: SetupMethod,
    pub(super) title: String,
    pub(super) editors: BTreeMap<String, LineEditor>,
    pub(super) secret: LineEditor,
    pub(super) clear: bool,
    pub(super) error: Option<(Option<String>, String)>,
    pub(super) manual: Option<LineEditor>,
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
                let default = match &field.input {
                    SetupInput::Text { default }
                    | SetupInput::Region { default }
                    | SetupInput::Address { default }
                    | SetupInput::Choice { default, .. } => default,
                    _ => return None,
                };
                let value = method
                    .target
                    .saved
                    .get(&field.id)
                    .or(default.as_ref())
                    .cloned()
                    .unwrap_or_default();
                Some((field.id.clone(), LineEditor::new(value)))
            })
            .collect();
        Self {
            layout: crate::tui::provider_form::provider_form(
                method
                    .fields
                    .iter()
                    .map(|field| (field.id.as_str(), field.label.as_str())),
            ),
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
            .is_some_and(|field| matches!(field.input, SetupInput::Key { .. }))
    }

    /// Whether typing edits row `id`, rather than picks or presses it.
    pub(in crate::tui) fn edits_text(&self, id: &str) -> bool {
        match self.field(id).map(|field| &field.input) {
            Some(SetupInput::Key { .. }) => self.method.target.key != SetupKey::Environment,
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
        } else if let Some(editor) = self.editors.get_mut(id).or(self.manual.as_mut()) {
            editor.retain_window(window);
        }
    }

    pub(super) fn endpoint_bound(&self) -> bool {
        self.method.provider.as_deref() == Some(rho_providers::provider::CliProxyApi::NAME)
            && self.method.auth.is_none()
    }

    pub(super) fn moved(&self) -> bool {
        let Some(address) = self.editors.get("address") else {
            return false;
        };
        let Some(old) = self.method.target.saved.get("address") else {
            return false;
        };
        let (Ok(old), Ok(new)) = (Url::parse(old), Url::parse(&address.value)) else {
            return false;
        };
        if self.endpoint_bound() {
            old.as_str().trim_end_matches('/') != new.as_str().trim_end_matches('/')
        } else {
            old.host() != new.host() || old.port_or_known_default() != new.port_or_known_default()
        }
    }

    pub(super) fn retained(&self) -> bool {
        self.method.target.key == SetupKey::Stored && !self.clear && !self.moved()
    }

    pub(super) fn choice(&self) -> InlineChoice {
        let row = |id: &str, label: &str| InlineChoiceOption::without_shortcut(id, label);
        let mut rows = if self.manual.is_some() {
            vec![row("model", "Model name")]
        } else {
            self.layout
                .fields
                .iter()
                .filter_map(|id| self.field(id))
                .map(|field| row(&field.id, &field.label))
                .collect()
        };
        if self.manual.is_none()
            && !self.endpoint_bound()
            && self.retained()
            && self
                .method
                .fields
                .iter()
                .any(|field| !field.required && self.secret_field(&field.id))
        {
            rows.push(row("clear", "Clear key"));
        }
        let action = if self.manual.is_some() {
            "Save anyway"
        } else if self.method.kind == rho_protocol::SetupKind::Login {
            "Sign in"
        } else if self.method.target.saved.contains_key("api") {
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
            if self.method.target.key != SetupKey::Environment {
                apply(&mut self.secret);
            }
        } else if let Some(editor) = self.editors.get_mut(id) {
            let before = (id == "address").then(|| editor.value.clone());
            apply(editor);
            if before.is_some_and(|address| address != editor.value) {
                self.secret.value.zeroize();
                self.secret.cursor = 0;
            }
        } else if let Some(editor) = &mut self.manual {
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
            .target
            .store
            .as_ref()
            .is_some_and(|store| store.selected_by == rho_protocol::StoreSelectedBy::Default)
            && (self.writes_key()
                || self.method.provider.is_none()
                || self.method.target.key == SetupKey::Unavailable)
    }

    pub(in crate::tui) fn writes_key(&self) -> bool {
        !self.secret.value.is_empty()
            || self.clear
            || (!self.endpoint_bound()
                && self.moved()
                && self.method.target.key == SetupKey::Stored)
    }

    pub(super) fn params(&self) -> ProviderSetupParams {
        let values = self
            .editors
            .iter()
            .map(|(id, editor)| (id.clone(), editor.value.trim().to_owned()))
            .collect();
        let mut params = ProviderSetupParams::new(
            self.method.target.clone(),
            values,
            ClientEnvironment::of_this_process(),
        );
        if self.writes_key() {
            params.key = Some(self.secret.value.clone());
        }
        params.model = self
            .manual
            .as_ref()
            .map(|editor| editor.value.trim().to_owned());
        params
    }
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
