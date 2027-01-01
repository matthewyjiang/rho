//! `/config` and `/advisor` in a daemon session (#1720).
//!
//! The root page holds the attached session's own options (model,
//! reasoning, fast mode, permission mode) and the local theme, then one row
//! per settings category: the agent's, from the daemon's schema, and the
//! `tui` client's. A category page lists its settings with their values. A
//! bool flips in place, a choice or model opens a page of its values, and
//! an integer or text opens the line editor, where an empty entry resets it.
//!
//! Every write goes to the daemon with the revision the TUI last saw
//! (`DaemonSession::set_config`), which names the TUI as its writer, so a
//! write sent before `rho/config/changed` for the last one arrives is not
//! refused for it; nothing changes here until that notification says so, nor
//! reads as saved until the daemon answered. Then an open page re-renders
//! with its search and selected row kept, and a `tui` client change takes
//! effect live. A refusal shows on the open page, which may cover the
//! transcript.

use rho_protocol::{
    Applies, ConfigLayer, ConfigSetParams, DaemonId, SettingChange, SettingKey, SettingKind,
    SettingSpec, SettingValue,
};

use super::{
    acting_row::withdraw_unseen,
    config_row::ConfigRow,
    daemon_requests::SettingsWords,
    daemon_settings::{unused_edits, DaemonSettings, SettingsNamespace},
    sync_config::ConfigScope,
    sync_state::SyncRead,
    text_input::TextInput,
    App, ComposerMode, Entry, PanelOverlay, PickerItem, TuiSettings, UiPicker,
};
use rho_sessions::config::SearchBackend;

/// A settings page, rebuilt from the cached settings whenever they change,
/// so returning to it shows what a child page saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ConfigPage {
    Root,
    ChildSessions(Option<super::child_sessions::Field>),
    SessionModel,
    SessionPermissionMode,
    Category {
        namespace: SettingsNamespace,
        id: String,
    },
    Setting {
        namespace: SettingsNamespace,
        key: SettingKey,
    },
    /// What is left to choose before this machine syncs all its settings.
    SyncSetup,
    /// The advisor model page `/advisor on` opens: choosing a model also
    /// turns the advisor on.
    AdvisorOn,
    /// `/machines`.
    Machines,
    /// A machine linked with this one.
    Machine {
        id: DaemonId,
    },
    /// What that machine may do here.
    MachineAccess {
        id: DaemonId,
    },
    /// What to link with this machine.
    LinkMachine,
    /// How linking a machine goes.
    Linking,
}

impl ConfigPage {
    /// Whether the page is one of `/machines`.
    pub(super) fn is_about_machines(&self) -> bool {
        match self {
            Self::Machines
            | Self::Machine { .. }
            | Self::MachineAccess { .. }
            | Self::LinkMachine
            | Self::Linking
            | Self::SyncSetup => true,
            Self::Root
            | Self::ChildSessions(_)
            | Self::SessionModel
            | Self::SessionPermissionMode
            | Self::Category { .. }
            | Self::Setting { .. }
            | Self::AdvisorOn => false,
        }
    }
}

/// What a settings view changed, as `daemon_transcript` hands it over.
pub(super) enum SettingsUpdate {
    Loaded(Box<DaemonSettings>),
    Changed(Box<rho_protocol::ConfigChangedParams>),
    /// The daemon's model list changed (`rho/model/changed`).
    ModelsChanged(Box<rho_protocol::ModelList>),
    /// A read failed, with why. The connection gets no changes then, so
    /// the settings read before are dropped rather than kept stale.
    Unreadable(String),
}

impl App {
    /// Opens `/config`. The daemon looks for hand edits of `config.toml` only
    /// when something asks it for the settings, which reading what syncs does,
    /// also on a machine that doesn't sync; what it finds refreshes the page.
    /// One too old to sync isn't asked.
    pub(super) fn open_daemon_config(&mut self) {
        self.config_scope = Some(ConfigScope::AllMachines);
        self.read_sync();
        if let Some(picker) = self.config_page_picker(&ConfigPage::Root) {
            self.input_ui.set_composer(ComposerMode::Picker(picker));
        }
    }

    /// Builds `page` from the session's options and the cached settings;
    /// `None` until the session's options arrived, or once its setting is
    /// gone.
    pub(super) fn config_page_picker(&mut self, page: &ConfigPage) -> Option<UiPicker> {
        let mut picker = match page {
            ConfigPage::Root => self.daemon_root_picker()?,
            ConfigPage::ChildSessions(field) => self.child_sessions_picker(*field)?,
            ConfigPage::SessionModel => self.daemon_model_picker()?,
            ConfigPage::SessionPermissionMode => self.daemon_permission_picker()?,
            ConfigPage::Category { namespace, id } => {
                let settings = self.daemon_settings.as_ref()?;
                let mut rows = settings.setting_rows(*namespace, id);
                self.show_hooks_trust_row(&mut rows);
                self.sync_setting_rows(&mut rows);
                UiPicker::config(settings.category_label(*namespace, id), rows)
            }
            ConfigPage::Setting { namespace, key } => {
                let settings = self.daemon_settings.as_ref()?;
                let label = settings.spec(*namespace, key)?.label.clone();
                let rows = match self.sync_value_rows(*namespace, key) {
                    Some(rows) => rows?,
                    None => settings.value_rows(*namespace, key)?,
                };
                UiPicker::config(label, rows)
            }
            ConfigPage::SyncSetup => self.sync_setup_picker()?,
            ConfigPage::AdvisorOn => self.advisor_on_picker()?,
            ConfigPage::Machines => self.machines_picker()?,
            ConfigPage::Machine { id } => self.machine_picker(id)?,
            ConfigPage::MachineAccess { id } => self.machine_access_picker(id)?,
            ConfigPage::LinkMachine => self.link_machine_picker()?,
            ConfigPage::Linking => self.linking_picker()?,
        };
        match page {
            // A page of values opens on the one in force, so Enter keeps it,
            // or shares it while no machine did.
            // The session's pages do it themselves, as `/model` and
            // `/permissions` open them too.
            ConfigPage::Setting { .. }
            | ConfigPage::AdvisorOn
            | ConfigPage::MachineAccess { .. }
            | ConfigPage::ChildSessions(Some(_)) => picker.select_badged(),
            ConfigPage::Root
            | ConfigPage::ChildSessions(None)
            | ConfigPage::Category { .. }
            | ConfigPage::SyncSetup
            | ConfigPage::SessionModel
            | ConfigPage::SessionPermissionMode
            | ConfigPage::Machines
            | ConfigPage::Machine { .. }
            | ConfigPage::LinkMachine
            | ConfigPage::Linking => {}
        }
        Some(
            self.with_config_scope(picker, page)
                .with_config_page(page.clone()),
        )
    }

    fn daemon_root_picker(&self) -> Option<UiPicker> {
        let options = self.daemon_options.as_ref()?;
        let session = |label: &str, row: ConfigRow| PickerItem {
            section: Some("Session".into()),
            ..PickerItem::new(label.into(), row.encode())
        };
        let mut items = vec![session("Model", ConfigRow::SessionModel)];
        if options.reasoning.is_some() {
            items.push(session("Reasoning", ConfigRow::SessionReasoning));
        }
        if options.fast_mode.is_some() {
            items.push(session("Fast mode", ConfigRow::SessionFastMode));
        }
        if let Some(enabled) = self.persistent_reasoning {
            let state = if enabled { "on" } else { "off" };
            items.push(session(
                &format!("Persistent reasoning (beta): {state}"),
                ConfigRow::SessionPersistentReasoning,
            ));
        }
        items.push(session("Permission mode", ConfigRow::SessionPermissionMode));
        if let Some(settings) = &self.daemon_settings {
            let mut rows = settings.category_rows();
            self.sync_root_rows(&mut rows);
            items.extend(rows);
        }
        let local = |label: &str, row: ConfigRow, detail: &str| PickerItem {
            section: Some("This terminal".into()),
            detail: Some(super::picker::PickerDetail::Text(detail.into())),
            ..PickerItem::new(label.into(), row.encode())
        };
        items.push(local(
            "Theme",
            ConfigRow::Theme,
            "The color theme, saved in tui.toml.",
        ));
        items.push(local(
            "Clear prompt history",
            ConfigRow::ClearPromptHistory,
            "Delete every saved composer prompt, after a confirmation.",
        ));
        Some(UiPicker::config("Config · saves automatically", items))
    }

    /// Rebuilds a config page so its rows show the current settings.
    /// Filter, selected row, and parent carry over. Nothing is selected where
    /// that row is gone, nothing matched, or it would do what the page didn't
    /// show, so that no key or click does what the person didn't choose; except
    /// that a page whose first row changes nothing selects that one where the
    /// row is gone. Pickers without a [`ConfigPage`], or whose page is gone,
    /// return unchanged.
    pub(super) fn refreshed_config_page(&mut self, stale: UiPicker) -> UiPicker {
        let Some(fresh) = stale
            .config_page()
            .and_then(|page| self.config_page_picker(&page))
        else {
            return stale;
        };
        Self::carry_config_selection(stale, fresh)
    }

    fn carry_config_selection(mut stale: UiPicker, mut fresh: UiPicker) -> UiPicker {
        let hidden = stale.selected_row().is_some() && stale.selected_item().is_none();
        // One that had no rows, as while syncing starts, opens like a new page.
        if !stale.items.is_empty() {
            let without_row = match stale.config_page() {
                // The first row only goes back or opens a question, whoever
                // took the selected one away. Not the first match, which may
                // share or link: a search that hides the first row leaves none
                // selected.
                Some(ConfigPage::SyncSetup | ConfigPage::Linking) if !hidden => fresh.selected,
                _ => fresh.items.len(),
            };
            // One that the search hides counts, as deleting the search may
            // select it again. Enter does nothing until then.
            fresh.selected = match stale.selected_row() {
                Some(row) => (fresh.items.iter())
                    .position(|item| item.value == row.value)
                    .unwrap_or(without_row),
                // One refresh left none selected, and so does the next.
                None => fresh.items.len(),
            };
        }
        withdraw_unseen(&stale, &mut fresh);
        fresh.filter = std::mem::take(&mut stale.filter);
        // The search finds the row only since the change: nobody chose it.
        if hidden && fresh.selected_item().is_some() {
            fresh.withdraw_selection();
        }
        fresh.keep_error_of(&stale);
        match stale.take_parent() {
            Some(parent) => fresh.with_parent(parent),
            None => fresh,
        }
    }

    /// Opens the root page at row `selected`, as a local action on it
    /// ends; without the session's options, the composer.
    pub(super) fn reopen_config_root(&mut self, selected: &str) {
        match self.config_page_picker(&ConfigPage::Root) {
            Some(mut picker) => {
                Self::restore_picker_position(&mut picker, selected, String::new());
                self.input_ui.set_composer(ComposerMode::Picker(picker));
            }
            None => self.input_ui.set_composer(ComposerMode::Input),
        }
    }

    /// Keeps the selected row of the open page through the change the person
    /// just sent from it.
    pub(super) fn expect_own_change(&mut self) {
        if let ComposerMode::Picker(picker) = self.input_ui.composer_mut() {
            picker.own_change = true;
        }
    }

    /// The change that [`Self::expect_own_change`] waits for was refused.
    pub(super) fn forget_own_change(&mut self) {
        if let ComposerMode::Picker(picker) = self.input_ui.composer_mut() {
            picker.own_change = false;
        }
    }

    /// Re-renders the open config page, as after a settings change. A
    /// page the settings no longer make, such as a category once they could
    /// not be read, gives way to the root page.
    pub(super) fn refresh_open_config_page(&mut self) {
        let ComposerMode::Picker(picker) = self.input_ui.composer() else {
            return;
        };
        let Some(page) = picker.config_page() else {
            return;
        };
        let has_parent = picker.has_parent();
        let Some(fresh) = self.config_page_picker(&page) else {
            match page {
                page if page.is_about_machines() => {
                    self.close_value_page();
                    // Its parent may be gone with it, as a machine's own page.
                    if self.on_machines_picker() {
                        self.refresh_open_config_page();
                    }
                }
                // The page it opened from shows the setting some other way,
                // or gives way in turn.
                ConfigPage::Setting { .. } if has_parent => {
                    self.close_value_page();
                    self.refresh_open_config_page();
                }
                ConfigPage::ChildSessions(_) => self.close_value_page(),
                _ => self.reopen_config_root(""),
            }
            return;
        };
        let ComposerMode::Picker(stale) = self.input_ui.take_composer() else {
            unreachable!("checked above");
        };
        let fresh = Self::carry_config_selection(stale, fresh);
        self.input_ui.set_composer(ComposerMode::Picker(fresh));
    }

    /// Runs a row of a config page.
    pub(super) fn commit_daemon_config(&mut self, value: &str) -> anyhow::Result<()> {
        let Some(row) = ConfigRow::parse(value) else {
            anyhow::bail!("unknown settings row");
        };
        if let ComposerMode::Picker(page) = self.input_ui.composer_mut() {
            page.clear_error();
            // This is the person's next step.
            page.own_change = false;
        }
        match row {
            ConfigRow::ChildPage { field } => {
                self.open_config_page(ConfigPage::ChildSessions(Some(field)));
            }
            ConfigRow::ChildEdit { edit } => self.save_child_choice(edit),
            // Child pages stack on the page they open from, so Esc returns
            // to it.
            ConfigRow::SessionModel => self.open_config_page(ConfigPage::SessionModel),
            ConfigRow::SessionPermissionMode => {
                self.open_config_page(ConfigPage::SessionPermissionMode);
            }
            ConfigRow::Category { namespace, id } => {
                self.open_config_page(ConfigPage::Category { namespace, id });
            }
            ConfigRow::SessionReasoning => return self.cycle_daemon_reasoning(),
            ConfigRow::SessionFastMode => return self.set_daemon_fast(/*on*/ None),
            ConfigRow::SessionPersistentReasoning => {
                return self.set_persistent_reasoning(/*on*/ None);
            }
            ConfigRow::SetPermissionMode { mode } => {
                self.close_value_page();
                self.set_daemon_permission(mode)?;
            }
            ConfigRow::Theme => return self.open_theme_picker_from_config(),
            ConfigRow::ClearPromptHistory => return self.prompt_clear_prompt_history(),
            ConfigRow::Setting { namespace, key } => {
                if key.as_str() == super::hooks_trust::KEY {
                    self.change_hooks_trust()?;
                } else if !self.open_sync_page(namespace, &key)? {
                    self.change_setting(namespace, key);
                }
            }
            ConfigRow::EnterValue { key } => self.change_setting(SettingsNamespace::Agent, key),
            ConfigRow::UseShared { key } => {
                self.close_value_page();
                self.use_shared(&key);
            }
            ConfigRow::Set {
                namespace,
                key,
                value,
            } => {
                self.close_value_page();
                self.write_scoped_setting(namespace, SettingChange::Set { key, value });
            }
            ConfigRow::Reset { namespace, key } => {
                self.close_value_page();
                self.write_scoped_setting(namespace, SettingChange::Reset { key });
            }
            ConfigRow::Machine(row) => return self.commit_machine_row(row),
            ConfigRow::Sync(row) => return self.commit_sync_row(row),
            ConfigRow::EnableAdvisor { model } => {
                self.close_value_page();
                self.enable_advisor(model);
            }
        }
        Ok(())
    }

    /// Opens `page` over the open one.
    pub(super) fn open_config_page(&mut self, page: ConfigPage) {
        if let Some(picker) = self.config_page_picker(&page) {
            self.open_child_picker(picker);
        }
    }

    /// Leaves a value page once a value is chosen: back to the page it
    /// opened from, or to the composer when it opened alone.
    pub(super) fn close_value_page(&mut self) {
        if !self.pop_picker_level() {
            self.input_ui.set_composer(ComposerMode::Input);
        }
    }

    /// Changes `key` as its kind does: a bool flips, a choice or model
    /// opens its values, an integer or text opens the line editor.
    fn change_setting(&mut self, namespace: SettingsNamespace, key: SettingKey) {
        let Some(settings) = &self.daemon_settings else {
            return;
        };
        let Some(spec) = settings.spec(namespace, &key) else {
            return;
        };
        let current = self.config_value(namespace, &key);
        match &spec.kind {
            SettingKind::Bool => {
                let on = matches!(
                    current.or_else(|| spec.default.clone()),
                    Some(SettingValue::Bool(true))
                );
                self.write_scoped_setting(
                    namespace,
                    SettingChange::Set {
                        key,
                        value: SettingValue::Bool(!on),
                    },
                );
            }
            SettingKind::Choice { .. } | SettingKind::Model { .. } => {
                self.open_config_page(ConfigPage::Setting { namespace, key });
            }
            SettingKind::Integer { min, max, unit } => {
                let range = match max {
                    Some(max) => format!("{min}–{max}"),
                    None => format!("at least {min}"),
                };
                let unit = match unit {
                    Some(rho_protocol::IntegerUnit::Percent) => " %",
                    Some(rho_protocol::IntegerUnit::Seconds) => " seconds",
                    Some(rho_protocol::IntegerUnit::Lines) => " lines",
                    Some(rho_protocol::IntegerUnit::Bytes) => " bytes",
                    _ => "",
                };
                let or_unlimited = if settings.takes_unlimited(namespace, &key) {
                    format!(" or {}", SettingValue::UNLIMITED)
                } else {
                    String::new()
                };
                let or_empty = match self.automatic_text(namespace, &key) {
                    Some(text) => format!(", empty for {text}"),
                    None => String::new(),
                };
                let value = match current {
                    Some(SettingValue::Integer(number)) => number.to_string(),
                    Some(SettingValue::Text(text)) => text,
                    _ => String::new(),
                };
                let (scope, label) = self.scoped_label(namespace, &key, status_label(&spec.label));
                // The range last, as a narrow terminal cuts it off.
                let label = format!("{label} ({range}{unit}{or_unlimited}{or_empty})");
                self.open_input_over_page(TextInput::setting(namespace, key, scope, label, value));
            }
            SettingKind::Text => {
                let (scope, label) = self.scoped_label(namespace, &key, status_label(&spec.label));
                let value = match current {
                    Some(SettingValue::Text(text)) => text,
                    _ => String::new(),
                };
                self.open_input_over_page(TextInput::setting(namespace, key, scope, label, value));
            }
            _ => self.set_status(format!(
                "this rho cannot change {}",
                status_label(&spec.label)
            )),
        }
    }

    /// Opens `input` over the open page, which returns once it closes.
    pub(super) fn open_input_over_page(&mut self, input: TextInput) {
        let ComposerMode::Picker(page) = self.input_ui.take_composer() else {
            return;
        };
        self.set_status_quiet(format!("edit {}", input.label()));
        self.input_ui
            .set_composer(ComposerMode::TextInput(input.with_return_picker(page)));
    }

    /// Saves what the line editor holds for `key`; empty resets it. Nothing
    /// is saved when it would no longer go to the machines of `scope`, which
    /// the editor named.
    pub(super) fn commit_setting_input(
        &mut self,
        namespace: SettingsNamespace,
        key: SettingKey,
        scope: Option<ConfigScope>,
        text: &str,
    ) {
        let Some(settings) = &self.daemon_settings else {
            return;
        };
        let Some(spec) = settings.spec(namespace, &key) else {
            return;
        };
        if self.setting_scope(namespace, &key) != scope {
            let label = status_label(&spec.label);
            self.close_setting_input();
            return self.show_settings_error(format!(
                "could not change {label}: what syncs changed meanwhile; try again"
            ));
        }
        let takes_unlimited = settings.takes_unlimited(namespace, &key);
        let text = text.trim();
        let change = if text.is_empty() {
            Ok(SettingChange::Reset { key })
        } else {
            match &spec.kind {
                SettingKind::Integer { .. }
                    if takes_unlimited && text.eq_ignore_ascii_case(SettingValue::UNLIMITED) =>
                {
                    Ok(SettingChange::Set {
                        key,
                        value: SettingValue::Text(SettingValue::UNLIMITED.into()),
                    })
                }
                SettingKind::Integer { .. } => text
                    .parse()
                    .map(|number| SettingChange::Set {
                        key,
                        value: SettingValue::Integer(number),
                    })
                    .map_err(|_| match takes_unlimited {
                        true => "enter a whole number or \"unlimited\"",
                        false => "enter a whole number",
                    }),
                _ => Ok(SettingChange::Set {
                    key,
                    value: SettingValue::Text(text.to_owned()),
                }),
            }
        };
        match change {
            Ok(change) => {
                self.close_setting_input();
                self.write_scoped_setting(namespace, change);
            }
            Err(problem) => self.insert_entry(&Entry::Error(format!(
                "could not save {}: {problem}",
                status_label(&spec.label)
            ))),
        }
    }

    /// Closes the line editor, back to the page it opened over.
    pub(super) fn close_setting_input(&mut self) {
        let page = match self.input_ui.composer_mut() {
            ComposerMode::TextInput(input) => input.take_return_picker(),
            _ => None,
        };
        match page {
            Some(page) => {
                self.set_status_quiet(page.title.clone());
                self.input_ui.set_composer(ComposerMode::Picker(page));
                self.refresh_open_config_page();
            }
            None => self.input_ui.set_composer(ComposerMode::Input),
        }
    }

    /// Writes `change`, from any page: after a yes when it deletes saved
    /// prompts, and with the advisor off when it resets the advisor's model.
    pub(super) fn write_setting(&mut self, namespace: SettingsNamespace, change: SettingChange) {
        if (self.turns_the_advisor_off(namespace, &change)).is_some() {
            self.reset_advisor_model();
            return;
        }
        let lowered = self
            .daemon_settings
            .as_ref()
            .and_then(|settings| settings.spec(namespace, change.key()))
            .and_then(|spec| {
                lowered_prompt_history_limit(
                    namespace,
                    spec,
                    &change,
                    self.info.services.settings.prompt_history_limit,
                )
            });
        if let Some(limit) = lowered {
            if let Err(error) = self.confirm_prompt_history_limit(limit, change) {
                self.insert_entry(&Entry::Error(error.to_string()));
            }
            return;
        }
        self.save_setting(namespace, change);
    }

    /// Sends `change` to the daemon, to say what it does once saved.
    pub(super) fn save_setting(&mut self, namespace: SettingsNamespace, change: SettingChange) {
        let Some(settings) = self.daemon_settings.as_ref() else {
            return;
        };
        let Some(spec) = settings.spec(namespace, change.key()) else {
            return;
        };
        let label = status_label(&spec.label);
        let shown = match &change {
            SettingChange::Set { value, .. } => settings.display_value(spec, Some(value)),
            SettingChange::Reset { key } => self
                .automatic_text(namespace, key)
                .unwrap_or_else(|| "default".into()),
        };
        let saved = match applies_status(spec.applies) {
            Some(when) => format!("{label}: {shown}; {when}"),
            None => format!("{label}: {shown}"),
        };
        self.send_settings(
            namespace,
            vec![change],
            SettingsWords {
                label,
                saved: Some(saved),
            },
        );
    }

    /// Saves `model`, chosen on setup's model step, as the conversation
    /// model while none is set up, so new sessions and the next launch run
    /// on it; one setup opened over on demand (`RHO_FIRST_RUN`) stays.
    pub(super) fn save_setup_model(
        &mut self,
        model: &rho_protocol::ModelRef,
        saved: Option<String>,
    ) {
        let key = SettingKey::new(rho_protocol::methods::CONVERSATION_MODEL);
        let Some(settings) = &self.daemon_settings else {
            self.insert_entry(&Entry::Error(
                "could not save the model: the settings are not loaded; choose it again in /config"
                    .into(),
            ));
            return;
        };
        if settings.value(SettingsNamespace::Agent, &key).is_some() {
            return;
        }
        let change = SettingChange::Set {
            key,
            value: SettingValue::Model(rho_protocol::ModelSelection::Rho {
                provider: model.provider.clone(),
                model: model.model.clone(),
            }),
        };
        self.send_settings(
            SettingsNamespace::Agent,
            vec![change],
            SettingsWords {
                label: "the model".into(),
                saved,
            },
        );
    }

    /// Sends `changes` as one write, whose end `words` says.
    pub(super) fn send_settings(
        &mut self,
        namespace: SettingsNamespace,
        changes: Vec<SettingChange>,
        words: SettingsWords,
    ) {
        let Some(settings) = &self.daemon_settings else {
            return;
        };
        let params = ConfigSetParams {
            namespace: namespace.wire(),
            layer: ConfigLayer::Global,
            revision: settings.values(namespace).revision.clone(),
            // `DaemonRequests` names the writer.
            writer: None,
            changes,
        };
        let failure = words.failure();
        if let Err(error) = self.info.session.daemon.set_config(params, words) {
            self.show_settings_error(format!("{failure}: {error}"));
        } else {
            self.expect_own_change();
        }
    }

    /// Says what could not be saved: on the open page of `/config` or `/mcp`, or `/hooks`,
    /// else in the transcript.
    pub(super) fn show_settings_error(&mut self, message: String) {
        if let Some(PanelOverlay::Hooks(hooks)) = self.window.panel_mut() {
            hooks.show_error(message);
            return;
        }
        match self.input_ui.composer_mut() {
            ComposerMode::Picker(picker)
                if picker.config_page().is_some() || picker.mcp_page().is_some() =>
            {
                picker.show_error(message);
            }
            _ => self.insert_entry(&Entry::Error(message)),
        }
    }

    /// Takes in what `daemon_session` read or was told of the settings.
    /// A file's problems show once each time they change; the daemon keeps
    /// its last good values meanwhile.
    pub(super) fn show_daemon_settings(&mut self, update: SettingsUpdate) {
        // The `tui` values to apply: all of them once loaded, then only
        // what each change names.
        let (tui_values, problems) = match update {
            SettingsUpdate::Loaded(settings) => {
                if let Some(error) = settings.unlisted_models() {
                    self.insert_entry(&Entry::Error(format!("could not list the models: {error}")));
                }
                let problems = settings.problems();
                let mut values = settings.values(SettingsNamespace::Tui).values.clone();
                if self.chat.streams.mode_from_shortcut {
                    values.remove(&SettingKey::new(
                        super::client_settings::OUTPUT_STREAMING_KEY,
                    ));
                }
                self.daemon_settings = Some(*settings);
                // A read under way was on the connection before.
                self.sync_read = SyncRead::Settled;
                self.sync_set_up = Default::default();
                self.tell_new_approvals();
                (Some(values), problems)
            }
            SettingsUpdate::Unreadable(error) => {
                // `/config` keeps the session's own options; the session
                // still runs.
                self.daemon_settings = None;
                self.insert_entry(&Entry::Error(format!(
                    "could not read the rho settings: {error}"
                )));
                self.refresh_open_config_page();
                self.refresh_hooks_overlay();
                return;
            }
            SettingsUpdate::ModelsChanged(models) => {
                if let Some(settings) = &mut self.daemon_settings {
                    settings.set_models(*models);
                }
                // The lists the daemon fetched also name models and say
                // what they can do.
                self.model_lists_refreshed();
                self.refresh_open_config_page();
                return;
            }
            SettingsUpdate::Changed(changed) => {
                let Some(applied) = self
                    .daemon_settings
                    .as_mut()
                    .and_then(|settings| settings.apply(*changed))
                else {
                    return;
                };
                if applied.namespace == SettingsNamespace::Agent {
                    // A session not opened yet will open on these.
                    self.info.session.daemon.config_changed();
                }
                (
                    (applied.namespace == SettingsNamespace::Tui).then_some(applied.changed),
                    applied.new_problems,
                )
            }
        };
        if !problems.is_empty() {
            self.insert_entry(&Entry::Error(unused_edits(&problems)));
        }
        if let Some(values) = tui_values {
            // A saved streaming mode replaces the shortcut's.
            if values.contains_key(&SettingKey::new(
                super::client_settings::OUTPUT_STREAMING_KEY,
            )) {
                self.chat.streams.mode_from_shortcut = false;
            }
            let next = self.info.services.settings.with_client_values(&values);
            self.apply_tui_settings(next);
        }
        self.refresh_open_config_page();
        self.refresh_hooks_overlay();
    }

    /// Makes `next` the TUI's settings, with each change's live effect.
    fn apply_tui_settings(&mut self, next: TuiSettings) {
        let TuiSettings {
            zen_mode,
            show_reasoning_output,
            output_streaming,
            show_header_hints,
            notifications,
            max_tool_output_lines,
            prompt_history_limit,
            check_for_updates,
            // Read on each pass of the event loop.
            window_title: _,
            // Local to `tui.toml`; the daemon never serves them.
            theme: _,
            keybindings,
            // Read once at startup; the settings page marks it restart-only.
            minimal_mode: _,
            // Read by every frame's render settings, which rebuild history
            // when it changes what shows.
            icons,
        } = next.clone();
        let runtime = &mut self.info.runtime;
        // Each changes how history renders.
        let rerender = runtime.zen_mode != zen_mode
            || runtime.show_reasoning_output != show_reasoning_output
            || runtime.max_tool_output_lines != max_tool_output_lines;
        runtime.zen_mode = zen_mode;
        runtime.show_reasoning_output = show_reasoning_output;
        runtime.max_tool_output_lines = max_tool_output_lines.max(1);
        runtime.show_header_hints = show_header_hints;
        runtime.notifications = notifications;
        runtime.icons = icons;
        let vim_changed = runtime.keybindings.editing_mode != keybindings.editing_mode;
        runtime.keybindings.editing_mode = keybindings.editing_mode;
        if rerender {
            self.chat.invalidate_from(0);
        }
        if vim_changed {
            // Start the draft in insert mode, as a fresh vim session would.
            self.input_ui.reset_vim();
        }
        if !check_for_updates {
            self.info.services.update_notice = None;
        }
        self.apply_streaming_mode(output_streaming);
        let history_limit_changed =
            self.info.services.settings.prompt_history_limit != prompt_history_limit;
        self.info.services.settings = next;
        if history_limit_changed {
            self.apply_prompt_history_limit(prompt_history_limit);
        }
    }
}

/// The prompt history limit `change` leaves, `spec`'s default for a reset,
/// when that deletes saved prompts: it lowers a limit that keeps some.
/// `0` stops saving and deletes nothing.
fn lowered_prompt_history_limit(
    namespace: SettingsNamespace,
    spec: &SettingSpec,
    change: &SettingChange,
    current: usize,
) -> Option<u64> {
    if namespace != SettingsNamespace::Tui
        || spec.key.as_str() != super::client_settings::PROMPT_HISTORY_LIMIT_KEY
    {
        return None;
    }
    let value = match change {
        SettingChange::Set { value, .. } => Some(value),
        SettingChange::Reset { .. } => spec.default.as_ref(),
    };
    match value {
        Some(&SettingValue::Integer(limit)) if limit > 0 && limit < current as u64 => Some(limit),
        _ => None,
    }
}

/// `label` as status text names it: lowercase, unless its first word is a
/// name: a search backend, or a word with an inner capital such as `MCP`.
pub(super) fn status_label(label: &str) -> String {
    let first = label.split_whitespace().next().unwrap_or_default();
    if first.chars().skip(1).any(char::is_uppercase)
        || SearchBackend::ALL
            .iter()
            .any(|backend| backend.label() == first)
    {
        return label.to_owned();
    }
    let mut chars = label.chars();
    match chars.next() {
        Some(head) => head.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// When a write takes effect, as its status says it.
pub(super) fn applies_status(applies: Applies) -> Option<&'static str> {
    match applies {
        Applies::NextTurn => Some("applies next turn"),
        Applies::NextSession => Some("applies to new sessions"),
        Applies::Restart => Some("applies once rho restarts"),
        Applies::Immediately | Applies::Unknown => None,
        _ => None,
    }
}

#[cfg(test)]
#[path = "settings_screen_tests.rs"]
mod tests;
