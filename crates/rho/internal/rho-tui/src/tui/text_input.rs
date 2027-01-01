//! Overlay single-line text input for settings and agent fields.

use rho_protocol::SettingKey;

use super::{
    daemon_settings::SettingsNamespace,
    display_width,
    line_editor::LineEditor,
    line_editor_view::EditorPresentation,
    picker::UiPicker,
    styled_line,
    sync_config::ConfigScope,
    truncate_one_line,
    view_composer::{editor_frame, ComposerFrame},
    LineFill, Theme,
};

/// Which overlay owns a [`TextInput`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TextInputTarget {
    /// A daemon setting's integer or text; `label` is the prompt's, with
    /// the range an integer takes.
    Setting {
        namespace: SettingsNamespace,
        /// Which machines a change goes to, as the label says; `None` when it
        /// is written to this machine's file as usual.
        scope: Option<ConfigScope>,
        key: SettingKey,
        label: String,
    },
    Extension {
        edit: super::extensions::Input,
        label: String,
        description: String,
        hint: Option<String>,
    },
    SetupModel(String),
    AgentField(AgentField),
    /// One step of the `/login` endpoint wizard, which owns its own state.
    CustomHost(super::custom_provider_login::CustomHostStep),
    /// A line typed on a `/machines` page; `label` is the prompt's.
    Machines {
        input: super::machines::MachinesInput,
        label: String,
    },
}

/// Editable agent frontmatter fields that use the shared line editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentField {
    Description,
    Model,
    Provider,
    Tools,
}

impl AgentField {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Description => "description",
            Self::Model => "model",
            Self::Provider => "provider",
            Self::Tools => "tools",
        }
    }

    /// Stable picker item value used to restore position after a text edit.
    pub(super) const fn value(self) -> &'static str {
        match self {
            Self::Description => "agent_field:description",
            Self::Model => "agent_field:model",
            Self::Provider => "agent_field:provider",
            Self::Tools => "agent_field:tools",
        }
    }
}

/// Shared unmasked/masked single-line overlay input.
#[derive(Clone, Debug)]
pub(super) struct TextInput {
    pub(super) target: TextInputTarget,
    pub(super) editor: LineEditor,
}

impl TextInput {
    pub(super) fn setting(
        namespace: SettingsNamespace,
        key: SettingKey,
        scope: Option<ConfigScope>,
        label: String,
        value: String,
    ) -> Self {
        Self {
            target: TextInputTarget::Setting {
                namespace,
                key,
                scope,
                label,
            },
            editor: LineEditor::new(value),
        }
    }

    pub(super) fn extension(
        edit: super::extensions::Input,
        label: String,
        value: String,
        description: String,
        hint: Option<String>,
    ) -> Self {
        Self {
            target: TextInputTarget::Extension {
                edit,
                label,
                description,
                hint,
            },
            editor: LineEditor::new(value),
        }
    }

    pub(super) fn agent_field(field: AgentField, value: impl Into<String>) -> Self {
        Self {
            target: TextInputTarget::AgentField(field),
            editor: LineEditor::new(value),
        }
    }

    /// A wizard step, seeded with `value` so a rejected entry is not discarded.
    pub(super) fn custom_host(
        step: super::custom_provider_login::CustomHostStep,
        value: impl Into<String>,
    ) -> Self {
        Self {
            target: TextInputTarget::CustomHost(step),
            editor: LineEditor::new(value),
        }
    }

    pub(super) fn machines(
        input: super::machines::MachinesInput,
        label: String,
        value: String,
    ) -> Self {
        Self {
            target: TextInputTarget::Machines { input, label },
            editor: LineEditor::new(value),
        }
    }

    pub(super) fn with_return_picker(mut self, picker: UiPicker) -> Self {
        self.editor = self.editor.with_return_picker(picker);
        self
    }

    pub(super) fn return_picker(&self) -> Option<&UiPicker> {
        self.editor.return_picker()
    }

    pub(super) fn take_return_picker(&mut self) -> Option<UiPicker> {
        self.editor.take_return_picker()
    }

    fn presentation(&self) -> EditorPresentation {
        match self.target {
            TextInputTarget::Extension { .. } => EditorPresentation::VisibleControls,
            TextInputTarget::SetupModel(_)
            | TextInputTarget::Setting { .. }
            | TextInputTarget::AgentField(_)
            | TextInputTarget::CustomHost(_)
            | TextInputTarget::Machines { .. } => EditorPresentation::Plain,
        }
    }

    pub(super) fn label(&self) -> &str {
        match &self.target {
            TextInputTarget::SetupModel(label)
            | TextInputTarget::Setting { label, .. }
            | TextInputTarget::Extension { label, .. }
            | TextInputTarget::Machines { label, .. } => label,
            TextInputTarget::AgentField(field) => field.label(),
            TextInputTarget::CustomHost(step) => step.label(),
        }
    }

    /// Footer verb for Enter. A wizard step advances; everything else saves.
    fn confirm_verb(&self) -> &'static str {
        match &self.target {
            TextInputTarget::CustomHost(_)
            | TextInputTarget::Machines { .. }
            | TextInputTarget::Extension {
                edit: super::extensions::Input::Source { .. },
                ..
            } => "Enter continue",
            TextInputTarget::SetupModel(_)
            | TextInputTarget::Setting { .. }
            | TextInputTarget::Extension { .. }
            | TextInputTarget::AgentField(_) => "Enter save",
        }
    }
}

pub(super) fn text_input_frame(input: &TextInput, width: usize) -> ComposerFrame {
    // Nothing is there to edit yet on a `/machines` page.
    let (prefix, separator) = match input.target {
        TextInputTarget::SetupModel(ref label) => {
            use super::{
                composer_layout::{content_width, prompt_width, PROMPT_PREFIX},
                render::wrap_text_lines,
            };
            use ratatui::{
                layout::Position,
                text::{Line, Span},
            };
            let viewport = input
                .editor
                .viewport(input.presentation(), content_width(width));
            let mut lines = wrap_text_lines(label, width, Theme::text_strong());
            let column = prompt_width() + viewport.cursor_column;
            let cursor = Position::new(column as u16, lines.len() as u16);
            lines.push(Line::from(vec![
                Span::styled(PROMPT_PREFIX, Theme::accent()),
                Span::styled(viewport.value, Theme::text()),
            ]));
            for hint in [
                "Rho can't check whether this name is right.",
                "Enter save · Esc cancel",
            ] {
                lines.push(Line::default());
                lines.extend(wrap_text_lines(hint, width, Theme::dim()));
            }
            let mut frame = ComposerFrame::new(lines, cursor);
            frame.editor_window = Some(viewport.window);
            return frame;
        }
        TextInputTarget::Machines { .. } => ("enter ", "  "),
        TextInputTarget::Extension {
            edit: super::extensions::Input::Source { .. },
            ..
        } => ("", super::composer_chrome::FOOTER_SEPARATOR),
        TextInputTarget::Extension { .. } => ("edit ", super::composer_chrome::FOOTER_SEPARATOR),
        TextInputTarget::Setting { .. }
        | TextInputTarget::AgentField(_)
        | TextInputTarget::CustomHost(_) => ("edit ", "  "),
    };
    let prompt = format!(
        "{prefix}{}{separator}{}",
        input.label(),
        super::composer_chrome::join_footer_parts([input.confirm_verb(), "Esc cancel"])
    );
    let presentation = input.presentation();
    let mut frame = editor_frame(&prompt, input.editor.viewport(presentation, width), width);
    if let TextInputTarget::Extension {
        description, hint, ..
    } = &input.target
    {
        let title = super::composer_chrome::join_footer_parts([
            description.as_str(),
            hint.as_deref().unwrap_or_default(),
        ]);
        let title = if display_width(&title) <= width {
            title
        } else {
            truncate_one_line(description, width)
        };
        if !title.is_empty() {
            frame.lines.insert(
                0,
                styled_line(title, width, Theme::text(), LineFill::Natural),
            );
            frame.cursor.y += 1;
        }
    }
    frame
}
