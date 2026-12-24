//! The shared setup by single setting, as `/config` lists them: a group,
//! such as the compaction threshold and target, is one [`Setting`] here and
//! a row for each of its members there.

use rho_protocol::{
    methods::{SharedEffect, SharedSettings, SharedStatus, SharedValue},
    SettingChange, SettingKey, SettingValue,
};

use super::view::{Setting, Side, Standing, View};

impl View {
    /// What `key` syncs as, alone or in its group; `None` for a setting that
    /// belongs to one machine, and while the settings can't be read
    /// ([`View::settings`] says why).
    pub(crate) fn holding(&self, key: &SettingKey) -> Option<Setting> {
        let SharedSettings::Available { items } = &self.setup.settings else {
            return None;
        };
        let holds = |value: &SharedValue| value.iter().any(|member| member.key() == key);
        items
            .iter()
            .find(|item| item.local.as_ref().is_some_and(|local| holds(&local.value)))
            .map(|item| self.setting(item.clone()))
    }

    /// The rest of `setting`'s group, with the values `change` leaves them at
    /// beside this machine's: the first to share one of the group shares them
    /// too.
    pub(crate) fn beside(
        &self,
        setting: &Setting,
        change: &SettingChange,
    ) -> Vec<(String, String)> {
        let shared = (setting.here())
            .and_then(|here| replaced(here, change))
            .unwrap_or_default();
        (shared.iter())
            .filter(|member| member.key() != change.key())
            .map(|member| {
                (
                    self.labels.label(member.key()),
                    self.labels.text(&shared, member),
                )
            })
            .collect()
    }

    /// What `change` leaves its setting at beside the rest of `setting` here,
    /// as a person reads it.
    pub(crate) fn change_text(&self, setting: &Setting, change: &SettingChange) -> String {
        let here = setting.here().map_or(&[][..], Vec::as_slice);
        self.labels.text(here, change)
    }

    /// What `value` leaves `key` at here; `None` for one left unset.
    pub(crate) fn value_in(
        &self,
        value: &[SettingChange],
        key: &SettingKey,
    ) -> Option<SettingValue> {
        let member = value.iter().find(|member| member.key() == key)?;
        self.labels.effect(value, member)
    }

    /// What resetting `key` in `value` leaves it at here; `None` for one left
    /// unset.
    pub(crate) fn reset_in(
        &self,
        value: &[SettingChange],
        key: &SettingKey,
    ) -> Option<SettingValue> {
        self.labels
            .effect(value, &SettingChange::Reset { key: key.clone() })
    }
}

impl Setting {
    /// The key [`View::holding`] finds it by; `None` when this rho doesn't
    /// know the setting.
    pub(crate) fn key(&self) -> Option<&SettingKey> {
        self.item.local.as_ref().map(|_| &self.item.item)
    }

    /// Whether `key` is the one its group is named after.
    pub(crate) fn is_led_by(&self, key: &SettingKey) -> bool {
        self.item.item == *key
    }

    /// This machine's value; `None` when this rho doesn't know the setting.
    pub(crate) fn here(&self) -> Option<&SharedValue> {
        self.item.local.as_ref().map(|local| &local.value)
    }

    /// Whether a person chose to keep this machine's value here before any
    /// machine shared one. [`View::unshared`] leaves these out.
    pub(crate) fn kept_unshared(&self) -> bool {
        self.standing == Standing::NotShared && self.item.status != SharedStatus::Separate
    }

    /// Whether that holds for a group, whose settings are only shared
    /// together.
    pub(crate) fn keeps_group(&self) -> bool {
        self.kept_unshared() && self.here().is_some_and(|here| here.len() > 1)
    }

    /// The value for all machines; `None` when no machine shared one yet, or
    /// while two are in conflict.
    pub(crate) fn shared(&self) -> Option<&SharedValue> {
        match self.standing {
            Standing::Conflict { .. } => None,
            // Two records of one value are no conflict.
            _ => Some(&self.item.records.first()?.value),
        }
    }
}

impl Side {
    pub(crate) fn value(&self) -> &SharedValue {
        &self.value
    }
}

/// `value` with the member that `change` names replaced; `None` when it has
/// no such member.
pub(super) fn replaced(value: &SharedValue, change: &SettingChange) -> Option<SharedValue> {
    let mut value = value.clone();
    let member = (value.iter_mut()).find(|member| member.key() == change.key())?;
    *member = change.clone();
    Some(value)
}

/// Whether a person who made `change` saw `effect` in it: it is the very
/// value they chose.
pub(super) fn names_itself(change: &SettingChange, effect: &SharedEffect) -> bool {
    let SettingChange::Set {
        key: changed,
        value: SettingValue::Text(chosen),
    } = change
    else {
        return false;
    };
    match effect {
        SharedEffect::Mode { key, to, .. } => key == changed && to == chosen,
        SharedEffect::Endpoint { key, to, .. } => key == changed && to.as_ref() == Some(chosen),
        // It follows from the change, which doesn't say so.
        _ => false,
    }
}
