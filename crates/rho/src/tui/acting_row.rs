//! Whether Enter on the selected row of a `/config` page still does what the
//! page showed, once a change from elsewhere rebuilt it.

use std::borrow::Cow;

use super::{
    config_row::ConfigRow,
    machines::MachineRow,
    picker::PickerDetail,
    sync_config::{shown_scope, ConfigScope},
    sync_machines::SyncRow,
    PickerBadgeTone, UiPicker,
};

/// Leaves nothing selected in `fresh` when Enter on its row would do something
/// that `stale`, the page before, didn't show. The person's own step from that
/// very row keeps it selected.
pub(super) fn withdraw_unseen(stale: &UiPicker, fresh: &mut UiPicker) {
    fresh.withdrawn.clone_from(&stale.withdrawn);
    let Some(after) = fresh.selected_row() else {
        return;
    };
    // None on a page that had no rows, which now opens like a new one.
    let before = stale.selected_row();
    // Only Tab switches between two scopes.
    let tab = matches!((shown_scope(stale), shown_scope(fresh)),
        (Some(before), Some(after)) if before != after);
    let own = stale.own_change && before.is_some_and(|before| before.value == after.value);
    // Over once the row shows any change, also where Enter opens a page.
    let shown = before.is_none_or(|before| {
        before.label != after.label
            || before.badge != after.badge
            || before.preview != after.preview
            || before.detail != after.detail
    });
    let acts = acting_text(fresh);
    let differs = match before {
        Some(_) => acts.is_some() && acts != acting_text(stale),
        None => acts.is_some_and(|acts| acts.says.is_some()),
    };
    // Enter kept the value in force, and would now bring it back.
    let brings_back = is_in_force(stale) && !is_in_force(fresh);
    let unseen = !tab && !own && (differs || brings_back);
    fresh.own_change = own && (tab || !shown);
    if unseen {
        fresh.withdraw_selection();
    }
}

/// Whether the row selected in `page` is one of a list of values, and the one
/// in force. The same badge is on a setting's own row, and on one that opens an
/// editor.
fn is_in_force(page: &UiPicker) -> bool {
    page.selected_row().is_some_and(|row| {
        let badge = row.badge.as_ref();
        badge.is_some_and(|badge| badge.tone == PickerBadgeTone::Selected)
            && !matches!(
                ConfigRow::parse(&row.value),
                Some(
                    ConfigRow::Setting { .. }
                        | ConfigRow::EnterValue { .. }
                        | ConfigRow::Machine(MachineRow::EnterFolders { .. })
                )
            )
    })
}

/// What a row that acts at once says of what Enter does.
#[derive(PartialEq)]
struct ActingText<'a> {
    /// The machines it changes: by the page, and by the row's section.
    scope: Option<ConfigScope>,
    section: Option<&'a str>,
    label: &'a str,
    says: Option<Cow<'a, str>>,
}

/// What the row selected in `page` says of what Enter on it does at once.
/// `None` where Enter opens something, or does what the row's value names, and
/// for the session's reasoning and fast mode, whose rows don't show their state.
fn acting_text(page: &UiPicker) -> Option<ActingText<'_>> {
    let row = page.selected_row()?;
    let scope = shown_scope(page);
    let detail = || row.detail.as_ref().map(PickerDetail::plain_text);
    let says = match ConfigRow::parse(&row.value)? {
        // It flips the value it shows.
        ConfigRow::Setting { .. } if row.space_confirms => {
            (row.badge.as_ref()).map(|badge| badge.text.as_str().into())
        }
        // Its label holds the value.
        ConfigRow::SessionPersistentReasoning => None,
        // The detail names the value taken over, or a permission mode that is
        // shared along.
        ConfigRow::UseShared { .. } | ConfigRow::Sync(SyncRow::Share) => detail(),
        ConfigRow::Set { .. } | ConfigRow::Reset { .. } => match scope {
            Some(ConfigScope::AllMachines) => detail(),
            Some(ConfigScope::ThisMachine) | None => None,
        },
        ConfigRow::ChildPage { .. }
        | ConfigRow::ChildEdit { .. }
        | ConfigRow::SessionModel
        | ConfigRow::SessionReasoning
        | ConfigRow::SessionFastMode
        | ConfigRow::SessionPermissionMode
        | ConfigRow::SetPermissionMode { .. }
        | ConfigRow::Theme
        | ConfigRow::ClearPromptHistory
        | ConfigRow::Category { .. }
        | ConfigRow::Setting { .. }
        | ConfigRow::Machine(_)
        | ConfigRow::EnterValue { .. }
        | ConfigRow::Sync(
            SyncRow::SetUp
            | SyncRow::Finish
            | SyncRow::Answer { .. }
            | SyncRow::Settings
            | SyncRow::Stop,
        )
        | ConfigRow::EnableAdvisor { .. } => return None,
    };
    Some(ActingText {
        scope,
        section: row.section.as_deref(),
        label: &row.label,
        says,
    })
}
