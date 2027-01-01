//! Whether projects' hooks are trusted on this machine, as `/hooks` and
//! `/config` show and change it.
//!
//! A project's hooks run commands as the user, outside the sandbox. So the
//! setting changes only through `rho/hooks/trust/set`, which an agent's
//! connection may not call, and turning it on asks first. Both views open
//! that one question ([`App::change_hooks_trust`]).

use rho_protocol::{ClientEnvironment, SettingKey, SettingValue};

use super::{
    config_row::ConfigRow,
    daemon_requests::SettingsWords,
    daemon_settings::{selected_badge, DaemonSettings, SettingsNamespace},
    hooks_overlay::HooksOverlay,
    inline_choice::{InlineChoiceModal, InlineChoiceOption},
    App, ComposerMode, InlineChoice, InlineChoicePending, PanelOverlay, PickerItem, UiPicker,
};
use rho_sessions::{hooks::TRUST_PROJECT_HOOKS_ENV, workspace::HooksSaid};

/// The setting, which `rho/config/set` refuses to change.
pub(super) const KEY: &str = "behavior.trust_project_hooks";
pub(super) const LABEL: &str = "Trust projects' hooks";
/// The answer that turns it on.
const TRUST: &str = "trust";

/// What the daemon says of the setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HooksTrust {
    /// The settings are not read.
    Unread,
    /// The daemon is from before the setting.
    TooOld,
    Setting {
        on: bool,
        /// This terminal's `RHO_TRUST_PROJECT_HOOKS` decides for the
        /// sessions opened from it.
        overridden: bool,
    },
}

impl HooksTrust {
    fn of(settings: Option<&DaemonSettings>, said: HooksSaid) -> Self {
        let Some(settings) = settings else {
            return Self::Unread;
        };
        let key = SettingKey::new(KEY);
        if settings.spec(SettingsNamespace::Agent, &key).is_none() {
            return Self::TooOld;
        }
        Self::Setting {
            // Off until someone sets it.
            on: settings.value(SettingsNamespace::Agent, &key) == Some(&SettingValue::Bool(true)),
            overridden: matches!(said, HooksSaid::Trust(_)),
        }
    }

    /// What the key that changes it does, or `None` when it can't change.
    pub(super) fn verb(self) -> Option<&'static str> {
        match self {
            Self::Unread | Self::TooOld => None,
            Self::Setting { on: false, .. } => Some("trust hooks…"),
            Self::Setting { on: true, .. } => Some("stop trusting hooks"),
        }
    }
}

/// `on`, as the views say it.
pub(super) fn state_word(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// Which sessions a change counts for.
pub(super) fn applies(overridden: bool) -> String {
    if overridden {
        format!("{TRUST_PROJECT_HOOKS_ENV} overrides it in this terminal")
    } else {
        "applies to new sessions".to_owned()
    }
}

/// What turning it on asks. Neither one `Enter` too many nor typed or pasted
/// text says yes.
fn question() -> anyhow::Result<InlineChoice> {
    InlineChoice::new(
        format!("{LABEL}?"),
        "Every project on this machine can then run commands as you, outside the sandbox, \
         without asking.",
        vec![
            InlineChoiceOption::without_shortcut("no", "Don't trust"),
            InlineChoiceOption::without_shortcut(TRUST, "Trust hooks"),
        ],
    )
}

impl App {
    pub(super) fn hooks_trust(&self) -> HooksTrust {
        let environment = ClientEnvironment::of_this_process().knowing_hooks_setting();
        HooksTrust::of(self.daemon_settings.as_ref(), HooksSaid::of(&environment))
    }

    /// Makes the setting's row among `rows`, a `/config` page's, say whether
    /// it is on, which unset is no, and what Enter does.
    pub(super) fn show_hooks_trust_row(&self, rows: &mut [PickerItem]) {
        let trust = self.hooks_trust();
        let HooksTrust::Setting { on, overridden } = trust else {
            return;
        };
        let row = ConfigRow::Setting {
            namespace: SettingsNamespace::Agent,
            key: SettingKey::new(KEY),
        }
        .encode();
        if let Some(item) = rows.iter_mut().find(|item| item.value == row) {
            item.badge = Some(selected_badge(state_word(on)));
            item.selection_verb = trust.verb();
            if overridden {
                let rest = item.detail.take();
                let rest = rest.map(|detail| detail.plain_text().into_owned());
                let detail = std::iter::once(format!("{}.", applies(overridden))).chain(rest);
                item.detail = Some(detail.collect::<Vec<_>>().join(" ").into());
            }
            item.detail_wraps = true;
        }
    }

    /// Turns the setting off, or asks before turning it on, over the open
    /// `/hooks` or `/config`, which returns after the answer.
    pub(super) fn change_hooks_trust(&mut self) -> anyhow::Result<()> {
        let HooksTrust::Setting { on, .. } = self.hooks_trust() else {
            return Ok(());
        };
        if on {
            self.set_hooks_trust(/*trusted*/ false);
            return Ok(());
        }
        let choice = question()?;
        let (hooks, parent_picker) = match self.window.panel() {
            Some(PanelOverlay::Hooks(_)) => {
                let Some(PanelOverlay::Hooks(overlay)) = self.take_panel() else {
                    unreachable!()
                };
                (Some(Box::new(overlay)), None)
            }
            None if matches!(self.input_ui.composer(), ComposerMode::Picker(_)) => {
                let ComposerMode::Picker(picker) = self.input_ui.take_composer() else {
                    unreachable!()
                };
                (None, Some(Box::new(picker)))
            }
            _ => return Ok(()),
        };
        self.input_ui
            .set_composer(ComposerMode::InlineChoice(InlineChoiceModal {
                choice,
                pending: InlineChoicePending::TrustHooks { hooks },
                parent_picker,
            }));
        self.set_status_quiet("trust projects' hooks");
        Ok(())
    }

    pub(super) fn submit_hooks_trust(
        &mut self,
        value: &str,
        hooks: Option<Box<HooksOverlay>>,
        parent: Option<Box<UiPicker>>,
    ) {
        self.close_hooks_trust_question(hooks, parent);
        if value == TRUST {
            self.set_hooks_trust(/*trusted*/ true);
        }
    }

    /// Returns to what the question opened over.
    pub(super) fn close_hooks_trust_question(
        &mut self,
        hooks: Option<Box<HooksOverlay>>,
        parent: Option<Box<UiPicker>>,
    ) {
        let Some(hooks) = hooks else {
            return self.restore_choice_parent_picker(parent);
        };
        self.open_panel(PanelOverlay::Hooks(*hooks));
        self.set_status_quiet("hooks");
        self.refresh_hooks_overlay();
    }

    fn set_hooks_trust(&mut self, trusted: bool) {
        let overridden = matches!(
            self.hooks_trust(),
            HooksTrust::Setting {
                overridden: true,
                ..
            }
        );
        // `/hooks` says it on the row itself.
        let says_so = matches!(self.window.panel(), Some(PanelOverlay::Hooks(_)));
        let words = SettingsWords {
            saved: (!says_so).then(|| {
                format!(
                    "{}: {}; {}",
                    super::settings_screen::status_label(LABEL),
                    state_word(trusted),
                    applies(overridden)
                )
            }),
            label: "trust in projects' hooks".into(),
        };
        let failure = words.failure();
        if let Err(error) = self.info.session.daemon.set_hooks_trust(trusted, words) {
            self.show_settings_error(format!("{failure}: {error}"));
        } else {
            self.expect_own_change();
        }
    }
}

#[cfg(test)]
#[path = "hooks_trust_tests.rs"]
mod tests;
