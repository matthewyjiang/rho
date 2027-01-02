use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use rho_protocol::{ConfigRevision, SettingEntry, ValueSource};

use super::*;
use crate::tui::{
    daemon_settings::{ListedModels, NamespaceValues},
    sync_state::SyncReading,
};
use rho_sessions::workspace::ProjectTrust;

/// The daemon's own schema, with the setting at `value`.
fn settings(knows_it: bool, value: Option<bool>) -> DaemonSettings {
    let mut schema = rho_sessions::config::agent_schema();
    if !knows_it {
        schema
            .schema
            .settings
            .retain(|spec| spec.key.as_str() != KEY);
    }
    let values = |values| NamespaceValues {
        revision: ConfigRevision::new("1"),
        values,
        errors: Vec::new(),
    };
    let entry = SettingEntry {
        value: value.map(SettingValue::Bool),
        source: ValueSource::Global,
    };
    DaemonSettings::new(
        schema,
        Vec::new(),
        values(BTreeMap::from([(SettingKey::new(KEY), entry)])),
        values(BTreeMap::new()),
        ListedModels::Unlisted(String::new()),
        SyncReading::Failed(String::new()),
    )
}

// Covers: `/hooks` and `/config` offer the change only where the daemon can
// make it, call a setting nobody chose off, and know when this terminal's
// variable decides instead. A daemon from before the setting would refuse
// the key.
// Owner: pure unit (the daemon's settings to what the views say)
#[test]
fn the_views_say_what_the_daemon_and_the_variable_say() {
    let silent = HooksSaid::Nothing;
    let said = HooksSaid::Trust(ProjectTrust::Untrusted);
    let setting = |on, overridden| HooksTrust::Setting { on, overridden };
    for (settings, said, trust, changes) in [
        (None, silent, HooksTrust::Unread, false),
        (
            Some(settings(false, None)),
            silent,
            HooksTrust::TooOld,
            false,
        ),
        (
            Some(settings(true, None)),
            silent,
            setting(false, false),
            true,
        ),
        (
            Some(settings(true, Some(false))),
            silent,
            setting(false, false),
            true,
        ),
        (
            Some(settings(true, Some(true))),
            silent,
            setting(true, false),
            true,
        ),
        (
            Some(settings(true, Some(true))),
            said,
            setting(true, true),
            true,
        ),
    ] {
        let shown = HooksTrust::of(settings.as_ref(), said);
        assert_eq!((shown, shown.verb().is_some()), (trust, changes));
    }
}
