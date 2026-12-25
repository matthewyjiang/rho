//! `/config` while this machine syncs: which machines a change applies to,
//! how each setting stands, and the pages that settle an override or a
//! conflict. While it doesn't, `/config` stays as `settings_screen` makes it.
//!
//! A group of settings that change together, such as the compaction threshold
//! and target, is one setting of `app::machines_sync` and a row for each of
//! its members here. A row shows its own member's values.

use rho_protocol::{
    methods::SharedValue, SettingChange, SettingKey, SettingKind, SettingSpec, SettingValue,
};

use super::{
    config_row::ConfigRow,
    daemon_requests::Settle,
    daemon_settings::{capitalized, selected_badge, DaemonSettings, SettingsNamespace},
    machines::shown,
    picker::{PickerDetail, PickerScope},
    settings_screen::{applies_status, status_label, ConfigPage},
    sync_machines::SyncRow,
    sync_state::{
        allowed, share_kept_choice, shared_status, sharing_allows, Attention, SyncTrouble,
    },
    App, InlineChoicePending, PickerBadge, PickerItem, UiPicker,
};
use crate::app::machines_sync::{mode_allows, Decision, Setting, Side, Standing, View};

const ALL_MACHINES: &str = "All machines";

/// Which machines a change made in `/config` applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConfigScope {
    AllMachines,
    ThisMachine,
}

/// The setting `spec` describes, as it syncs.
struct Synced<'a> {
    settings: &'a DaemonSettings,
    view: &'a View,
    spec: &'a SettingSpec,
    setting: Setting,
}

/// How a change made on a page of `/config` is carried out.
enum Settling {
    Send(Box<Settle>),
    /// It is the value in force, and choosing that keeps it.
    InForce,
    /// The setting doesn't sync, so it is written to this machine's file.
    Unsynced,
    /// It does, but the daemon can't share it as it stands in the file, such
    /// as an agent's model that names no provider. With its label.
    Unable(String),
}

/// The page Enter on a row opens for how its setting stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncPage {
    /// What to do with the values: see `App::open_sync_answer`.
    Answer,
    /// Its values, below the row that removes the override.
    Values,
}

/// What a row says beside its value.
struct Mark {
    badge: Option<PickerBadge>,
    preview: String,
    detail: String,
    /// What Enter does, when it opens a page of its own.
    verb: Option<&'static str>,
}

impl Synced<'_> {
    /// Whether two values differ in this row's own member.
    fn differs(&self, a: &SharedValue, b: &SharedValue) -> bool {
        self.view.value_in(a, &self.spec.key) != self.view.value_in(b, &self.spec.key)
    }

    /// Whether this row is the one to say how its setting stands: its member
    /// differs between `values`, or none does and it leads the group.
    fn speaks(&self, values: &[&SharedValue]) -> bool {
        let differs = |key: &SettingKey| {
            values
                .windows(2)
                .any(|two| self.view.value_in(two[0], key) != self.view.value_in(two[1], key))
        };
        if differs(&self.spec.key) {
            return true;
        }
        let members = values.first().into_iter().flat_map(|value| value.iter());
        self.setting.is_led_by(&self.spec.key) && !members.into_iter().any(|m| differs(m.key()))
    }

    fn text(&self, value: &SharedValue) -> String {
        let member = self.view.value_in(value, &self.spec.key);
        // It may be another machine's.
        shown(&self.settings.display_value(self.spec, member.as_ref()))
    }

    /// What resetting this row's own member for `scope` leaves it at.
    fn reset_text(&self, scope: ConfigScope) -> String {
        let value = (self.value(scope)).and_then(|now| self.view.reset_in(now, &self.spec.key));
        shown(&self.settings.display_value(self.spec, value.as_ref()))
    }

    /// The whole value `scope` shows and changes: this machine's too while no
    /// machine shared one. `None` while the machines are in conflict.
    fn value(&self, scope: ConfigScope) -> Option<&SharedValue> {
        match (scope, &self.setting.standing) {
            (ConfigScope::AllMachines, Standing::Conflict { .. }) => None,
            (ConfigScope::ThisMachine, _) | (_, Standing::NotShared) => self.setting.here(),
            (ConfigScope::AllMachines, _) => self.setting.shared(),
        }
    }

    /// What the row says of how the setting stands; `None` when there is only
    /// its value to show.
    fn mark(&self, scope: ConfigScope) -> Option<Mark> {
        let this = self.view.this_machine.name.clone();
        let all = scope == ConfigScope::AllMachines;
        if let Standing::Conflict { sides, .. } = &self.setting.standing {
            let values: Vec<_> = sides.iter().map(Side::value).collect();
            let pair = (sides.iter())
                .map(|side| format!("{}: {}", side.machines.join(", "), self.text(side.value())))
                .collect::<Vec<_>>()
                .join(" · ");
            let differs = values.windows(2).any(|two| self.differs(two[0], two[1]));
            return Some(if !differs && !self.setting.is_led_by(&self.spec.key) {
                // Another member of its group is in conflict, and they change
                // together.
                Mark {
                    // Alone, this machine may have another value of it.
                    badge: all.then(|| selected_badge(self.text(values[0]))),
                    preview: format!("Changes together with {}", self.setting.label),
                    detail: format!(
                        "In conflict with {}. They change together.",
                        self.setting.label
                    ),
                    verb: all.then_some("resolve"),
                }
            } else if all {
                Mark {
                    badge: Some(Attention::Conflict.badge()),
                    detail: format!("{pair}."),
                    preview: pair,
                    verb: Some("resolve"),
                }
            } else {
                Mark {
                    badge: None,
                    preview: "Conflict".into(),
                    detail: format!("Conflict. {pair}."),
                    verb: None,
                }
            });
        }
        if self.setting.kept_unshared() {
            let on = format!("Override on {this}");
            return Some(Mark {
                badge: None,
                preview: if all { on.clone() } else { "Override".into() },
                detail: format!("{on}. No machine shares a value yet."),
                verb: None,
            });
        }
        if self.setting.standing == Standing::NotShared {
            return Some(Mark {
                badge: None,
                preview: "Not synced yet".into(),
                detail: String::new(),
                verb: None,
            });
        }
        let (here, shared) = (self.setting.here()?, self.setting.shared()?);
        if !self.speaks(&[here, shared]) {
            // Its group is answered as one.
            self.page(scope)?;
            let needs = Attention::of(&self.setting.standing)?;
            let (needs, label) = (needs.label(), &self.setting.label);
            return Some(Mark {
                badge: None,
                preview: format!("{needs}, with {label}"),
                detail: format!("{needs}, together with {label}."),
                verb: Some("review"),
            });
        }
        let (here, shared) = (self.text(here), self.text(shared));
        let (preview, detail, verb) = match &self.setting.standing {
            Standing::NotShared | Standing::Same | Standing::Conflict { .. } => return None,
            Standing::Override { .. } if all => (
                format!("Override on {this}: {here}"),
                format!("Override on {this}: {here}."),
                None,
            ),
            Standing::Override { .. } => (
                // The value is below the list, as a longer text is cut off here.
                "Override".into(),
                format!("Override on {this}. Shared: {shared}."),
                None,
            ),
            Standing::Undecided { .. } if all => (
                format!("To choose on {this}: {here}"),
                format!("To choose on {this}: {here}."),
                Some("choose"),
            ),
            Standing::Undecided { .. } => (
                "To choose".into(),
                format!("To choose on {this}. Shared: {shared}."),
                None,
            ),
            Standing::Approval { from, .. } => (
                "Approval required".into(),
                format!("Approval required on {this}: {here} → {shared}, from {from}."),
                all.then_some("review"),
            ),
            Standing::Waiting { why, .. } => {
                let why = capitalized(&why.text(&this));
                let detail = if all {
                    format!("{why}. {this}: {here}.")
                } else {
                    format!("{why}. Shared: {shared}.")
                };
                (why, detail, all.then_some("choose"))
            }
        };
        Some(Mark {
            badge: None,
            preview,
            detail,
            verb,
        })
    }

    /// The first row of the value page for all machines, which removes this
    /// machine's override; `None` without one.
    fn settling_row(&self) -> Option<PickerItem> {
        if !self.speaks(&[self.setting.here()?, self.setting.shared()?]) {
            return None;
        }
        let this = self.view.this_machine.name.clone();
        let Standing::Override {
            here,
            shared,
            allows,
        } = &self.setting.standing
        else {
            return None;
        };
        let change = format!("{here} → {shared}");
        Some(PickerItem {
            section: Some(format!("Override on {this}")),
            detail: Some(PickerDetail::Text(
                std::iter::once(change.clone())
                    .chain(allowed(allows))
                    .collect::<Vec<_>>()
                    .join(" · "),
            )),
            detail_wraps: true,
            preview: Some(change),
            selection_verb: Some("remove"),
            ..PickerItem::new(
                "Remove override".into(),
                ConfigRow::UseShared {
                    key: self.spec.key.clone(),
                }
                .encode(),
            )
        })
    }

    /// The value page of `scope`. For all machines, one with an override
    /// offers to remove it first; the values below are those for all machines
    /// then, also of a setting that otherwise changes without a page.
    fn value_rows(&self, scope: ConfigScope) -> Option<Vec<PickerItem>> {
        if self.page(scope) == Some(SyncPage::Answer) {
            return None;
        }
        let (namespace, key) = (SettingsNamespace::Agent, &self.spec.key);
        let value = self.value(scope)?;
        let current = self.view.value_in(value, key);
        let is_set = (value.iter())
            .any(|member| member.key() == key && matches!(member, SettingChange::Set { .. }));
        let current = current.as_ref();
        let rows = self.settings.value_rows_at(namespace, key, current, is_set);
        // The first to share one of a group shares the others with it.
        let along = match (scope, &self.setting.standing) {
            (ConfigScope::AllMachines, Standing::NotShared) if !self.setting.is_led_by(key) => {
                sharing_allows(self.view, std::slice::from_ref(&self.setting))
            }
            _ => Vec::new(),
        };
        // The current value may be another machine's.
        let rows = rows.map(|rows| -> Vec<_> {
            (rows.into_iter())
                .map(|row| {
                    let allows = match ConfigRow::parse(&row.value) {
                        Some(ConfigRow::Set { key, value, .. }) => mode_allows(&key, &value),
                        Some(ConfigRow::Reset { key, .. }) => match &self.spec.default {
                            Some(default) => mode_allows(&key, default),
                            None => None,
                        }
                        // The row's own detail is about this machine's file.
                        .or((scope == ConfigScope::AllMachines)
                            .then_some("All machines use the default.")),
                        _ => None,
                    };
                    let allows = allows.map(|allows| PickerDetail::Text(allows.into()));
                    let says_more = allows.is_some() || !along.is_empty();
                    let detail = allows.or(row.detail);
                    PickerItem {
                        label: shown(&row.label),
                        detail_wraps: says_more || row.detail_wraps,
                        detail: match along.is_empty() {
                            true => detail,
                            false => Some(PickerDetail::Text(
                                (detail.iter())
                                    .map(|detail| detail.plain_text().into_owned())
                                    .chain(along.iter().cloned())
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            )),
                        },
                        ..row
                    }
                })
                .collect()
        });
        let Some(settling) = (scope == ConfigScope::AllMachines)
            .then(|| self.settling_row())
            .flatten()
        else {
            return rows;
        };
        let rows = rows.unwrap_or_else(|| match self.spec.kind {
            SettingKind::Bool => [true, false]
                .into_iter()
                .map(SettingValue::Bool)
                .map(|value| PickerItem {
                    badge: (current == Some(&value)).then(|| selected_badge("current")),
                    ..PickerItem::new(
                        self.settings.display_value(self.spec, Some(&value)),
                        ConfigRow::Set {
                            namespace,
                            key: key.clone(),
                            value,
                        }
                        .encode(),
                    )
                })
                .collect(),
            _ => vec![PickerItem {
                badge: Some(selected_badge("current")),
                ..PickerItem::new(
                    // It may be another machine's.
                    shown(&self.settings.display_value(self.spec, current)),
                    ConfigRow::EnterValue { key: key.clone() }.encode(),
                )
            }],
        });
        Some(
            std::iter::once(settling)
                .chain(rows.into_iter().map(|row| PickerItem {
                    section: Some(ALL_MACHINES.into()),
                    // This machine has another value now.
                    badge: row.badge.map(|badge| PickerBadge {
                        text: "for all machines".into(),
                        ..badge
                    }),
                    ..row
                }))
                .collect(),
        )
    }
}

impl DaemonSettings {
    /// `key` as it syncs; `None` for one that doesn't, or while this machine
    /// syncs nothing.
    fn synced(&self, namespace: SettingsNamespace, key: &SettingKey) -> Option<Synced<'_>> {
        if namespace != SettingsNamespace::Agent {
            return None;
        }
        let view = self.sync().filter(|view| view.is_syncing())?;
        Some(Synced {
            settings: self,
            view,
            spec: self.spec(namespace, key)?,
            setting: view.holding(key)?,
        })
    }

    /// Makes [`Self::setting_rows`]' rows show `scope`'s values, and how each
    /// setting stands.
    fn scope_setting_rows(&self, scope: ConfigScope, rows: &mut [PickerItem]) {
        for row in rows {
            let Some(ConfigRow::Setting { namespace, key }) = ConfigRow::parse(&row.value) else {
                continue;
            };
            let Some(synced) = self.synced(namespace, &key) else {
                if self
                    .spec(namespace, &key)
                    .is_some_and(|spec| spec.per_machine)
                {
                    row.preview = Some("Per machine".into());
                }
                continue;
            };
            if let Some(value) = synced.value(scope) {
                row.badge = Some(selected_badge(synced.text(value)));
            }
            let Some(mark) = synced.mark(scope) else {
                continue;
            };
            if mark.badge.is_some() {
                row.badge = mark.badge;
            }
            row.preview = Some(mark.preview);
            if !mark.detail.is_empty() {
                let help = row.detail.take();
                let help = help.map(|detail| detail.plain_text().into_owned());
                let detail = std::iter::once(mark.detail).chain(help);
                row.detail = Some(PickerDetail::Text(detail.collect::<Vec<_>>().join(" ")));
                row.detail_wraps = true;
            }
            if let Some(verb) = mark.verb {
                row.selection_verb = Some(verb);
            }
            // Space flips a value in place, not one that opens a page.
            if synced.page(scope).is_some() {
                row.space_confirms = false;
                if mark.verb.is_none() {
                    row.selection_verb = Some("change");
                }
            }
        }
    }

    /// Makes [`Self::category_rows`]' rows say which hold a setting that
    /// stands apart, and lists the terminal's own with the terminal.
    fn mark_category_rows(&self, rows: &mut [PickerItem]) {
        for row in rows {
            let Some(ConfigRow::Category { namespace, id }) = ConfigRow::parse(&row.value) else {
                continue;
            };
            if namespace == SettingsNamespace::Tui {
                row.section = Some("This terminal".into());
                continue;
            }
            let standings = (self.keys_in(namespace, &id))
                .filter_map(|key| self.synced(namespace, key))
                .filter_map(|synced| Attention::of(&synced.setting.standing));
            row.badge = standings.min().map(Attention::badge);
        }
    }
}

impl Synced<'_> {
    /// The page Enter on the setting's row opens for how it stands; `None`
    /// when Enter changes the setting as its kind does.
    fn page(&self, scope: ConfigScope) -> Option<SyncPage> {
        if scope == ConfigScope::ThisMachine {
            return None;
        }
        match &self.setting.standing {
            Standing::NotShared | Standing::Same => None,
            Standing::Conflict { .. } | Standing::Approval { .. } | Standing::Undecided { .. } => {
                Some(SyncPage::Answer)
            }
            Standing::Waiting { here, .. } => here.as_ref().map(|_| SyncPage::Answer),
            Standing::Override { .. } => self.settling_row().map(|_| SyncPage::Values),
        }
    }
}

impl App {
    /// The scope `/config` shows and changes; `None` when it has none: this
    /// machine doesn't sync, or a command opened the page alone, which
    /// changes this machine as the command does.
    fn scope(&self) -> Option<ConfigScope> {
        self.syncing()?;
        self.config_scope
    }

    /// Tab: the open page again, for the other scope.
    pub(super) fn switch_config_scope(&mut self) {
        let Some(scope) = self.scope() else {
            return;
        };
        self.config_scope = Some(scope.other());
        self.refresh_open_config_page();
    }

    /// The first page's `items` as `/config` shows them while this machine syncs.
    pub(super) fn sync_root_rows(&self, items: &mut [PickerItem]) {
        if let (Some(_), Some(settings)) = (self.scope(), &self.daemon_settings) {
            settings.mark_category_rows(items);
        }
    }

    /// The rows of an agent category, as `scope` has them.
    pub(super) fn sync_setting_rows(&self, items: &mut [PickerItem]) {
        if let (Some(scope), Some(settings)) = (self.scope(), &self.daemon_settings) {
            settings.scope_setting_rows(scope, items);
        }
    }

    /// The rows of `key`'s value page while it syncs, `None` in turn when it
    /// has no such page in this scope; `None` when it doesn't sync.
    pub(super) fn sync_value_rows(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<Option<Vec<PickerItem>>> {
        let scope = self.scope()?;
        let synced = self.daemon_settings.as_ref()?.synced(namespace, key)?;
        Some(synced.value_rows(scope))
    }

    /// `picker` with the scope line, when what `page` changes syncs.
    pub(super) fn with_config_scope(&self, picker: UiPicker, page: &ConfigPage) -> UiPicker {
        // A command that opened the page alone changes this machine.
        let trouble = (self.config_scope.is_some())
            .then(|| self.lasting_sync_trouble())
            .flatten();
        let has_scope = match page {
            // Some of its rows belong to this machine or session alone, so
            // each category says the scope instead.
            ConfigPage::Root => {
                return match trouble {
                    Some(trouble) => picker.with_scope(PickerScope::Only(trouble.text())),
                    None => picker,
                }
            }
            ConfigPage::Category { namespace, .. } => *namespace == SettingsNamespace::Agent,
            ConfigPage::Setting { namespace, key } => {
                (self.daemon_settings.as_ref()).is_some_and(|settings| {
                    settings.synced(*namespace, key).is_some()
                        // It isn't known whether it does.
                        || (trouble.is_some()
                            && *namespace == SettingsNamespace::Agent
                            && (settings.spec(*namespace, key))
                                .is_some_and(|spec| !spec.per_machine))
                })
            }
            ConfigPage::ChildSessions(_)
            | ConfigPage::Machines
            | ConfigPage::Machine { .. }
            | ConfigPage::MachineAccess { .. }
            | ConfigPage::LinkMachine
            | ConfigPage::Linking
            | ConfigPage::SyncSetup
            | ConfigPage::SessionModel
            | ConfigPage::SessionPermissionMode
            | ConfigPage::AdvisorOn => false,
        };
        if !has_scope {
            return picker;
        }
        if let Some(trouble) = trouble {
            let text = match trouble {
                SyncTrouble::SavesHere(_) => {
                    "Saves on this machine only: could not read what syncs"
                }
                SyncTrouble::Refuses(_) => {
                    "Synced settings can't change: could not read what syncs"
                }
            };
            return picker.with_scope(PickerScope::Only(text.into()));
        }
        let (Some(scope), Some(view)) = (self.scope(), self.syncing()) else {
            return picker;
        };
        let name = |of: ConfigScope| (of.title(view), of == scope);
        picker.with_scope(PickerScope::Either {
            other: scope.other().names(view),
            scopes: [ConfigScope::AllMachines, ConfigScope::ThisMachine].map(name),
        })
    }

    /// The value `/config` changes `key` from: `scope`'s while it syncs, else
    /// this machine's.
    pub(super) fn config_value(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<SettingValue> {
        let settings = self.daemon_settings.as_ref()?;
        match (self.scope(), settings.synced(namespace, key)) {
            (Some(scope), Some(synced)) => {
                (synced.value(scope)).and_then(|value| synced.view.value_in(value, key))
            }
            _ => settings.value(namespace, key).cloned(),
        }
    }

    /// What resetting `key` leaves it at, when rho chooses that: for `scope`
    /// while it syncs, else on this machine.
    pub(super) fn automatic_text(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<String> {
        let settings = self.daemon_settings.as_ref()?;
        if !settings.is_automatic(namespace, key) {
            return None;
        }
        Some(match (self.scope(), settings.synced(namespace, key)) {
            (Some(scope), Some(synced)) => synced.reset_text(scope),
            _ => settings.display_value(
                settings.spec(namespace, key)?,
                settings.automatic_value(key).as_ref(),
            ),
        })
    }

    /// Opens the page that settles how `key` stands, when Enter on its row
    /// does that rather than change it.
    pub(super) fn open_sync_page(
        &mut self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> anyhow::Result<bool> {
        let synced =
            (self.daemon_settings.as_ref()).and_then(|settings| settings.synced(namespace, key));
        let (Some(scope), Some(synced)) = (self.scope(), synced) else {
            return Ok(false);
        };
        match synced.page(scope) {
            None => return Ok(false),
            Some(SyncPage::Answer) => {
                let setting = synced.setting.clone();
                self.open_sync_answer(setting)?;
            }
            Some(SyncPage::Values) => self.open_config_page(ConfigPage::Setting {
                namespace,
                key: key.clone(),
            }),
        }
        Ok(true)
    }

    /// Which machines a change of `key` goes to; `None` for one that doesn't
    /// sync.
    pub(super) fn setting_scope(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
    ) -> Option<ConfigScope> {
        self.daemon_settings.as_ref()?.synced(namespace, key)?;
        self.scope()
    }

    /// [`Self::setting_scope`], and `label` as the line editor names it, with
    /// those machines.
    pub(super) fn scoped_label(
        &self,
        namespace: SettingsNamespace,
        key: &SettingKey,
        label: String,
    ) -> (Option<ConfigScope>, String) {
        let scope = self.setting_scope(namespace, key);
        let label = match (scope, self.syncing()) {
            (Some(scope), Some(view)) => format!("{label} on {}", scope.names(view)),
            _ => label,
        };
        (scope, label)
    }

    /// Writes `change`, made on a page of `/config`, to the machines the page
    /// says: the file on this machine for a setting that doesn't sync.
    pub(super) fn write_scoped_setting(
        &mut self,
        namespace: SettingsNamespace,
        change: SettingChange,
    ) {
        let Some(scope) = self.scope() else {
            return self.write_setting(namespace, change);
        };
        let spec = (self.daemon_settings.as_ref())
            .and_then(|settings| settings.spec(namespace, change.key()));
        if let (SettingsNamespace::Agent, Some(SyncTrouble::Refuses(why)), Some(spec)) =
            (namespace, self.sync_trouble(), spec)
        {
            if !spec.per_machine {
                let label = status_label(&spec.label);
                return self.show_settings_error(format!("could not change {label}: {why}"));
            }
        }
        let settling = self.settling(scope, namespace, change.clone());
        if matches!(settling, Settling::Unsynced) {
            // Turns the advisor off too, where that goes with it.
            return self.write_setting(namespace, change);
        }
        // Off first, and only then without a model: the two sync apart.
        let off = (self.turns_the_advisor_off(namespace, &change))
            .map(|off| (self.settling(scope, namespace, off.clone()), off));
        let mut settles = Vec::new();
        for (settling, change) in off.into_iter().chain([(settling, change)]) {
            match settling {
                Settling::Send(settle) => settles.push(*settle),
                Settling::InForce => {}
                Settling::Unsynced => self.write_setting(namespace, change),
                Settling::Unable(label) => {
                    return self.show_settings_error(format!(
                        "could not change {label} on all machines: it can't sync as it is set up here"
                    ));
                }
            }
        }
        if settles.is_empty() {
            return;
        }
        let Some(choice) = share_kept_choice(&settles) else {
            return self.send_settles(settles);
        };
        let asked = choice.and_then(|choice| {
            let pending = InlineChoicePending::SyncShareKept(settles);
            self.open_choice_over_picker(choice, pending, "share them all?")
        });
        if let Err(error) = asked {
            self.show_settings_error(format!("could not change the setting: {error}"));
        }
    }

    /// What makes `change` for `scope`.
    fn settling(
        &self,
        scope: ConfigScope,
        namespace: SettingsNamespace,
        change: SettingChange,
    ) -> Settling {
        let Some(synced) = (self.daemon_settings.as_ref())
            .and_then(|settings| settings.synced(namespace, change.key()))
        else {
            let spec = (self.daemon_settings.as_ref())
                .and_then(|settings| settings.spec(namespace, change.key()));
            return match spec {
                Some(spec)
                    if namespace == SettingsNamespace::Agent
                        && scope == ConfigScope::AllMachines
                        && !spec.per_machine
                        && !spec.read_only =>
                {
                    Settling::Unable(status_label(&spec.label))
                }
                _ => Settling::Unsynced,
            };
        };
        // No value is in force for all machines before one is shared.
        let unshared =
            scope == ConfigScope::AllMachines && synced.setting.standing == Standing::NotShared;
        let now = synced.value(scope);
        let unchanged = match &change {
            // The number in use while unset moves with the rest of its group,
            // so choosing that very number still changes the setting.
            SettingChange::Set { key, .. } if synced.settings.is_automatic(namespace, key) => {
                now.is_some_and(|now| now.contains(&change))
            }
            // One at its default is shared as that, not as the value.
            SettingChange::Set { key, value } => {
                now.and_then(|now| synced.view.value_in(now, key)).as_ref() == Some(value)
            }
            SettingChange::Reset { .. } => now.is_some_and(|now| now.contains(&change)),
        };
        if unchanged && !unshared {
            // Enter on the value in force keeps it.
            return Settling::InForce;
        }
        let shown = match &change {
            SettingChange::Set { value, .. } => {
                synced.settings.display_value(synced.spec, Some(value))
            }
            SettingChange::Reset { key } if synced.settings.is_automatic(namespace, key) => {
                synced.reset_text(scope)
            }
            SettingChange::Reset { .. } => {
                let default = synced.spec.default.as_ref();
                let default = synced.settings.display_value(synced.spec, default);
                format!("default ({default})")
            }
        };
        let label = status_label(&synced.spec.label);
        // The answer tells of this machine alone: another may keep an
        // override, or take the value later.
        let mut done = match scope {
            ConfigScope::AllMachines => {
                shared_status(&synced.setting, &label, &shown, "all machines")
            }
            ConfigScope::ThisMachine => format!("{label} on {}: {shown}", scope.names(synced.view)),
        };
        // Nobody was asked about these, as nobody kept them.
        let along = match unshared && !synced.setting.kept_unshared() {
            true => synced.view.beside(&synced.setting, &change),
            false => Vec::new(),
        };
        if !along.is_empty() {
            let along = along
                .iter()
                .map(|(label, value)| format!("{label}: {value}"));
            done = format!(
                "{done}; also shared: {}",
                along.collect::<Vec<_>>().join(", ")
            );
        }
        if let Some(when) = applies_status(synced.spec.applies) {
            done = format!("{done}; {when}");
        }
        let (decision, elsewhere) = match scope {
            ConfigScope::AllMachines => (
                // One kept alone is shared only by choosing that very value.
                if synced.setting.keeps_group() || synced.setting.kept_unshared() && unchanged {
                    Decision::ForAllWithKept(change)
                } else {
                    Decision::ForAll(change)
                },
                Some(shared_status(
                    &synced.setting,
                    &label,
                    &shown,
                    "the other machines",
                )),
            ),
            ConfigScope::ThisMachine => (Decision::OnlyHere(change), None),
        };
        Settling::Send(Box::new(Settle {
            view: synced.view.clone(),
            setting: synced.setting.clone(),
            decision,
            label,
            done,
            elsewhere,
        }))
    }

    /// Removes this machine's override of the setting `key` is part of.
    pub(super) fn use_shared(&mut self, key: &SettingKey) {
        let Some(setting) = (self.syncing()).and_then(|view| view.holding(key)) else {
            return;
        };
        let Standing::Override { shared, .. } = &setting.standing else {
            return self.set_status("the setting changed meanwhile; try again");
        };
        if !setting.can_use_shared() {
            return self.set_status(format!(
                "could not change {}: this machine can't use the shared value",
                status_label(&setting.label)
            ));
        }
        let done = format!(
            "{} on this machine: {shared}, as on all machines",
            status_label(&setting.label)
        );
        self.settle(setting, Decision::UseShared, done, /*elsewhere*/ None);
    }
}

/// Whether Enter on the row selected in `fresh` would share settings with all
/// machines, though in `stale`, the page before, that row said something else
/// or shared nothing.
pub(super) fn shares_unseen(stale: &UiPicker, fresh: &UiPicker) -> bool {
    // Only the person's own Tab leaves this machine's scope.
    let own = shown_scope(stale) == Some(ConfigScope::ThisMachine);
    let text = sharing_text(fresh);
    !own && text.is_some() && text != sharing_text(stale)
}

/// What the row selected in `page` says, when Enter on it shares settings with
/// all machines. The detail names a permission mode that goes along.
fn sharing_text(page: &UiPicker) -> Option<(&str, Option<&PickerDetail>)> {
    let row = page.items.get(page.selected)?;
    let shares = match ConfigRow::parse(&row.value)? {
        ConfigRow::Sync(SyncRow::Share) => true,
        ConfigRow::Set { .. } | ConfigRow::Reset { .. } => {
            shown_scope(page) == Some(ConfigScope::AllMachines)
        }
        // A switch shares the value it flips to, and no permission mode along
        // with it. The others open something or change this machine alone.
        ConfigRow::ChildPage { .. }
        | ConfigRow::ChildEdit { .. }
        | ConfigRow::SessionModel
        | ConfigRow::SessionReasoning
        | ConfigRow::SessionFastMode
        | ConfigRow::SessionPersistentReasoning
        | ConfigRow::SessionPermissionMode
        | ConfigRow::SetPermissionMode { .. }
        | ConfigRow::Theme
        | ConfigRow::ClearPromptHistory
        | ConfigRow::Category { .. }
        | ConfigRow::Setting { .. }
        | ConfigRow::Machine(_)
        | ConfigRow::EnterValue { .. }
        | ConfigRow::UseShared { .. }
        | ConfigRow::Sync(
            SyncRow::SetUp
            | SyncRow::Finish
            | SyncRow::Answer { .. }
            | SyncRow::Settings
            | SyncRow::Stop,
        )
        | ConfigRow::EnableAdvisor { .. } => false,
    };
    shares.then_some((row.label.as_str(), row.detail.as_ref()))
}

/// The machines that the changes on `page` go to, where Tab switches them.
fn shown_scope(page: &UiPicker) -> Option<ConfigScope> {
    let PickerScope::Either { scopes, .. } = page.scope()? else {
        return None;
    };
    // In the order of [`App::with_config_scope`].
    let [(_, all_machines), _] = scopes;
    Some(match all_machines {
        true => ConfigScope::AllMachines,
        false => ConfigScope::ThisMachine,
    })
}

impl ConfigScope {
    fn other(self) -> Self {
        match self {
            Self::AllMachines => Self::ThisMachine,
            Self::ThisMachine => Self::AllMachines,
        }
    }

    /// The machines, as a status names them.
    fn names(self, view: &View) -> String {
        match self {
            Self::AllMachines => "all machines".into(),
            Self::ThisMachine => format!("{} only", view.this_machine.name),
        }
    }

    /// The machines, as the line above the rows names them.
    fn title(self, view: &View) -> String {
        match self {
            Self::AllMachines => ALL_MACHINES.into(),
            Self::ThisMachine => self.names(view),
        }
    }
}
