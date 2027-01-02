use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[path = "inline_choice_render.rs"]
mod render;
pub(super) use render::inline_choice_frame;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InlineChoiceOption {
    pub(super) value: String,
    /// The letter that picks it; none in a choice only Enter answers.
    pub(super) shortcut: Option<char>,
    alternate_shortcut: Option<char>,
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) available: bool,
}

impl InlineChoiceOption {
    pub(super) fn available(
        value: impl Into<String>,
        shortcut: char,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            value: value.into(),
            shortcut: Some(shortcut),
            alternate_shortcut: None,
            label: label.into(),
            detail: detail.into(),
            available: true,
        }
    }

    /// An option no typed key picks. In a choice of only these, typed or
    /// pasted text does nothing: Enter answers, once the arrows moved to
    /// the option.
    pub(super) fn without_shortcut(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            shortcut: None,
            alternate_shortcut: None,
            label: label.into(),
            detail: String::new(),
            available: true,
        }
    }

    pub(super) fn with_alternate_shortcut(mut self, shortcut: char) -> Self {
        self.alternate_shortcut = Some(shortcut);
        self
    }

    pub(super) fn unavailable(
        value: impl Into<String>,
        shortcut: char,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            available: false,
            ..Self::available(value, shortcut, label, detail)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InlineChoice {
    pub(super) title: String,
    /// Each of its lines wraps, and keeps the spaces it begins with.
    pub(super) description: String,
    pub(super) options: Vec<InlineChoiceOption>,
    active: usize,
    pub(super) layout: ChoiceLayout,
    pub(super) escape_verb: Option<&'static str>,
}

/// How an [`InlineChoice`] shows and takes keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChoiceLayout {
    /// Its options as rows, picked with the arrows, Enter or a shortcut.
    Options,
    /// A yes-or-no question, with no option rows: Enter answers
    /// [`CONFIRMED`] and Esc cancels. ↓ scrolls on through a description
    /// that doesn't fit, and ↑ goes back to its top. The footer names Enter's
    /// `verb`, then `hints`, the keys its owner takes while it shows.
    Confirm {
        verb: &'static str,
        hints: Vec<String>,
        /// How many pages ↓ scrolled the description on.
        page: usize,
    },
    /// Something to read, with nothing to pick: only Esc closes it.
    Notice,
    /// The action is committed to the daemon. Only its result closes this view.
    Progress,
}

/// What a [`ChoiceLayout::Confirm`] choice answers when Enter says yes.
pub(super) const CONFIRMED: &str = "confirm";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum InlineChoiceKeyOutcome {
    Handled,
    Cancelled,
    Selected(String),
}

#[derive(Debug)]
pub(super) struct InlineChoiceModal {
    pub(super) choice: InlineChoice,
    pub(super) pending: InlineChoicePending,
    pub(super) parent_picker: Option<Box<super::UiPicker>>,
}

impl InlineChoiceModal {
    /// Whether the focused row is a text field, which shows the caret.
    pub(super) fn edits_text(&self) -> bool {
        matches!(&self.pending, InlineChoicePending::ProviderForm(form)
            if form.edits_text(self.choice.selected_value()))
    }
}

#[derive(Debug)]
pub(super) enum InlineChoicePending {
    Providers,
    ConnectingProvider(Box<super::provider_setup::Form>),
    RetryProviders {
        purpose: super::provider_picker::LoginPurpose,
        requested: Option<String>,
    },
    ProviderForm(Box<super::provider_setup::Form>),
    CredentialStore {
        next: super::login::StoreChoiceNext,
    },
    RefreshSetupSettings(super::login::StoreChoiceNext),
    SetupModel,
    ClaudeCodeLogin,
    ClaudeCodeRelogin,
    ClaudeCodeLogout,
    EnableExtension(super::extensions::Change),
    DeleteAgent(rho_sessions::agent::UserAgentFile),
    DeleteWorkflowPlan {
        plan_id: String,
    },
    DeleteWorkflowRun {
        run_id: String,
    },
    ClearPromptHistory,
    /// `change` lowers the prompt history limit, which deletes older
    /// prompts, so it waits for a yes.
    LowerPromptHistoryLimit {
        change: rho_protocol::SettingChange,
    },
    /// A model switch that hands the conversation off, which waits for a
    /// yes.
    SwitchModel(super::model_switch::PendingSwitch),
    /// A choice on a `/machines` page.
    Machines(super::machines::MachinesChoice),
    /// What this machine does with a value another one shared.
    SyncAnswer(Box<rho_daemon_link::machines_sync::Setting>),
    /// Whether to sync this machine's settings: with those the question said
    /// become the shared ones.
    SyncStart(Vec<rho_daemon_link::machines_sync::Setting>),
    /// Whether to make changes that share values this machine keeps for itself.
    SyncShareKept(Vec<super::daemon_requests::Settle>),
    /// How to stop syncing what the view shows.
    SyncStop(Box<rho_daemon_link::machines_sync::View>),
    /// Whether to trust projects' hooks, asked over `/hooks` when it holds
    /// that, else over a `/config` page.
    TrustHooks {
        hooks: Option<Box<super::hooks_overlay::HooksOverlay>>,
    },
}

impl InlineChoiceModal {
    /// Whether something it opened over returns once it closes.
    pub(super) fn returns(&self) -> bool {
        self.parent_picker.is_some()
            || matches!(
                self.pending,
                InlineChoicePending::TrustHooks { hooks: Some(_) }
            )
    }
}

impl InlineChoicePending {
    /// Whether the choice can be answered while a turn runs.
    pub(super) fn resolves_during_turn(&self) -> bool {
        match self {
            Self::SwitchModel(_)
            | Self::EnableExtension(_)
            | Self::Machines(_)
            | Self::SyncAnswer(_)
            | Self::SyncStart(_)
            | Self::SyncShareKept(_)
            | Self::SyncStop(_)
            | Self::TrustHooks { .. } => true,
            Self::Providers
            | Self::ConnectingProvider(_)
            | Self::RetryProviders { .. }
            | Self::ProviderForm(_)
            | Self::SetupModel
            | Self::CredentialStore { .. }
            | Self::RefreshSetupSettings(_)
            | Self::ClaudeCodeLogin
            | Self::ClaudeCodeRelogin
            | Self::ClaudeCodeLogout
            | Self::DeleteAgent(_)
            | Self::DeleteWorkflowPlan { .. }
            | Self::DeleteWorkflowRun { .. }
            | Self::ClearPromptHistory
            | Self::LowerPromptHistoryLimit { .. } => false,
        }
    }
}

impl InlineChoice {
    pub(super) fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        options: Vec<InlineChoiceOption>,
    ) -> anyhow::Result<Self> {
        let active = options
            .iter()
            .position(|option| option.available)
            .ok_or_else(|| anyhow::anyhow!("inline choice has no available options"))?;
        Ok(Self {
            title: title.into(),
            description: description.into(),
            options,
            active,
            escape_verb: None,
            layout: ChoiceLayout::Options,
        })
    }

    /// A yes-or-no question (see [`ChoiceLayout::Confirm`]).
    pub(super) fn confirm(
        title: impl Into<String>,
        description: impl Into<String>,
        verb: &'static str,
        hints: Vec<String>,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            options: Vec::new(),
            active: 0,
            escape_verb: None,
            layout: ChoiceLayout::Confirm {
                verb,
                hints,
                page: 0,
            },
        }
    }

    /// Something to read (see [`ChoiceLayout::Notice`]).
    pub(super) fn notice(title: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            options: Vec::new(),
            active: 0,
            escape_verb: None,
            layout: ChoiceLayout::Notice,
        }
    }

    pub(super) fn progress(title: impl Into<String>) -> Self {
        Self {
            layout: ChoiceLayout::Progress,
            ..Self::notice(title, "")
        }
    }

    pub(super) fn selected_value(&self) -> &str {
        &self.options[self.active].value
    }

    /// Focuses option `index` when it exists and is available; `false`
    /// leaves the focus where it was.
    pub(super) fn focus_option(&mut self, index: usize) -> bool {
        if !self
            .options
            .get(index)
            .is_some_and(|option| option.available)
        {
            return false;
        }
        self.active = index;
        true
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> InlineChoiceKeyOutcome {
        match &mut self.layout {
            ChoiceLayout::Options => self.handle_option_key(key),
            ChoiceLayout::Confirm { page, .. } => match (key.modifiers, key.code) {
                (KeyModifiers::NONE, KeyCode::Enter) => {
                    InlineChoiceKeyOutcome::Selected(CONFIRMED.to_owned())
                }
                (_, KeyCode::Esc) => InlineChoiceKeyOutcome::Cancelled,
                (_, KeyCode::Down | KeyCode::PageDown) => {
                    *page = page.saturating_add(1);
                    InlineChoiceKeyOutcome::Handled
                }
                (_, KeyCode::Up | KeyCode::PageUp) => {
                    *page = 0;
                    InlineChoiceKeyOutcome::Handled
                }
                _ => InlineChoiceKeyOutcome::Handled,
            },
            ChoiceLayout::Progress => InlineChoiceKeyOutcome::Handled,
            ChoiceLayout::Notice => match key.code {
                KeyCode::Esc => InlineChoiceKeyOutcome::Cancelled,
                _ => InlineChoiceKeyOutcome::Handled,
            },
        }
    }

    /// Whether typed keys answer it (see
    /// [`InlineChoiceOption::without_shortcut`]).
    fn takes_typed_keys(&self) -> bool {
        self.options.iter().any(|option| option.shortcut.is_some())
    }

    fn handle_option_key(&mut self, key: KeyEvent) -> InlineChoiceKeyOutcome {
        match (key.modifiers, key.code) {
            (_, KeyCode::Char(_)) if !self.takes_typed_keys() => InlineChoiceKeyOutcome::Handled,
            (KeyModifiers::NONE, KeyCode::Enter | KeyCode::Char(' ')) => {
                InlineChoiceKeyOutcome::Selected(self.selected_value().to_string())
            }
            (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(key)) => {
                let normalized = key.to_ascii_lowercase();
                let Some(index) = self.options.iter().position(|option| {
                    option.available
                        && [option.shortcut, option.alternate_shortcut]
                            .into_iter()
                            .flatten()
                            .any(|shortcut| shortcut.eq_ignore_ascii_case(&normalized))
                }) else {
                    return InlineChoiceKeyOutcome::Handled;
                };
                self.active = index;
                InlineChoiceKeyOutcome::Selected(self.selected_value().to_string())
            }
            (_, KeyCode::Esc) => InlineChoiceKeyOutcome::Cancelled,
            (_, KeyCode::Up | KeyCode::Left) => {
                self.move_previous();
                InlineChoiceKeyOutcome::Handled
            }
            (_, KeyCode::Down | KeyCode::Right) => {
                self.move_next();
                InlineChoiceKeyOutcome::Handled
            }
            _ => InlineChoiceKeyOutcome::Handled,
        }
    }

    fn move_previous(&mut self) {
        if let Some(index) = (0..self.active)
            .rev()
            .find(|index| self.options[*index].available)
        {
            self.active = index;
        }
    }

    fn move_next(&mut self) {
        if let Some(index) =
            (self.active + 1..self.options.len()).find(|index| self.options[*index].available)
        {
            self.active = index;
        }
    }
}

#[cfg(test)]
#[path = "inline_choice_tests.rs"]
mod tests;
