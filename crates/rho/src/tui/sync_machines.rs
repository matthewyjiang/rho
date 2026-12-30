//! Syncing in `/machines`: the changes that wait for an approval here, how
//! this machine's settings stand, and turning syncing on and off.

use std::collections::BTreeMap;

use rho_protocol::SettingKey;
use serde::{Deserialize, Serialize};

use super::{
    config_row::ConfigRow,
    daemon_requests::SyncChange,
    picker::PickerDetail,
    settings_screen::ConfigPage,
    sync_config::ConfigScope,
    sync_setup::{stop_row, unfinished_row},
    sync_state::{approvals, Attention, SyncReading},
    App, Entry, InlineChoice, InlineChoicePending, PickerBadge, PickerBadgeTone, PickerItem,
    UiPicker,
};
use crate::{
    app::{
        machines_client::labels::and_list,
        machines_sync::{is_near, NoRestore, Setting, Standing, Stop, View},
    },
    tui::inline_choice::InlineChoiceOption,
};

/// A row about syncing in `/machines`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "sync", rename_all = "snake_case")]
pub(super) enum SyncRow {
    /// Asks whether to turn syncing on.
    SetUp,
    /// Opens what is left to choose since.
    Finish,
    /// Shares this machine's settings that no machine shared yet.
    Share,
    /// Asks what to do with `key`'s setting, which waits for an answer.
    Answer { key: SettingKey },
    /// Opens `/config`.
    Settings,
    /// Asks how to stop.
    Stop,
}

/// The rows about syncing, by where the page puts them.
#[derive(Default)]
pub(super) struct SyncRows {
    /// What waits for an answer, above the machines.
    pub(super) waiting: Vec<PickerItem>,
    /// Below them.
    pub(super) settings: Vec<PickerItem>,
}

/// How to stop, as the choices' values.
const HERE: &str = "here";
const EVERYWHERE: &str = "everywhere";
const RESTORE: &str = "restore";

impl App {
    /// The rows about syncing; none on a daemon that can't.
    pub(super) fn sync_machine_rows(&self) -> SyncRows {
        let section = Some("Sync settings".to_owned());
        let reading = (self.daemon_settings.as_ref()).map(|settings| settings.sync_reading());
        let view = match reading {
            None | Some(SyncReading::Unsupported) => return SyncRows::default(),
            Some(SyncReading::Failed(why)) => {
                return SyncRows {
                    waiting: Vec::new(),
                    settings: vec![PickerItem {
                        section,
                        ..unreadable(settings_item(), why)
                    }],
                }
            }
            Some(SyncReading::Read(view)) => view,
        };
        if !view.is_syncing() {
            let detail = match &view.machines {
                Err(why) => format!("Can't read which machines are linked: {why}"),
                Ok(machines) if machines.is_empty() => {
                    "Add another machine to sync settings.".to_owned()
                }
                Ok(_) => "Keeps settings the same on all your machines.".to_owned(),
            };
            return SyncRows {
                waiting: Vec::new(),
                settings: vec![PickerItem {
                    section,
                    badge: Some(PickerBadge {
                        text: "Experimental".into(),
                        tone: PickerBadgeTone::Muted,
                    }),
                    detail: Some(PickerDetail::Text(detail)),
                    detail_wraps: true,
                    selection_verb: Some("set up"),
                    ..PickerItem::new("Set up…".into(), ConfigRow::Sync(SyncRow::SetUp).encode())
                }],
            };
        }
        let mut waiting: Vec<_> = (approvals(view).unwrap_or_default().iter())
            .filter_map(|setting| approval_row(view, setting))
            .collect();
        let unfinished = unfinished_row(view).map(|row| PickerItem {
            section: section.clone(),
            ..row
        });
        waiting.extend(unfinished);
        SyncRows {
            waiting,
            settings: vec![
                PickerItem {
                    section: section.clone(),
                    ..settings_row(view)
                },
                PickerItem {
                    section,
                    ..stop_row(view)
                },
            ],
        }
    }

    pub(super) fn commit_sync_row(&mut self, row: SyncRow) -> anyhow::Result<()> {
        match row {
            SyncRow::SetUp => self.ask_to_sync()?,
            SyncRow::Finish => self.finish_set_up(),
            SyncRow::Share => self.share_the_rest(),
            SyncRow::Answer { key } => match self.syncing().and_then(|view| view.holding(&key)) {
                Some(setting) => self.open_sync_answer(setting)?,
                // It is settled meanwhile.
                None => self.refresh_open_config_page(),
            },
            SyncRow::Settings => {
                self.config_scope = Some(ConfigScope::AllMachines);
                self.open_config_page(ConfigPage::Root);
            }
            SyncRow::Stop => {
                if let Some(view) = self.syncing().cloned() {
                    let choice = stop_choice(&view)?;
                    let pending = InlineChoicePending::SyncStop(Box::new(view));
                    self.open_choice_over_picker(choice, pending, "stop syncing settings?")?;
                }
            }
        }
        Ok(())
    }

    /// Stops as the person chose on [`stop_choice`]'s page.
    pub(super) fn submit_sync_stop(
        &mut self,
        value: &str,
        view: View,
        parent: Option<Box<UiPicker>>,
    ) {
        self.restore_choice_parent_picker(parent);
        let how = Stop {
            everywhere: value == EVERYWHERE,
            restore: value == RESTORE,
        };
        let stop = SyncChange::Stop {
            view: Box::new(view),
            how,
        };
        if let Err(error) = self.info.session.daemon.change_sync(stop) {
            self.insert_entry(&Entry::Error(format!("could not stop syncing: {error}")));
        }
    }
}

fn approval_row(view: &View, setting: &Setting) -> Option<PickerItem> {
    let Standing::Approval {
        here,
        proposed,
        from,
        ..
    } = &setting.standing
    else {
        return None;
    };
    let key = setting.key()?.clone();
    let (change, from) = (
        format!("{here} → {proposed}"),
        format!("Change from {from}"),
    );
    Some(PickerItem {
        section: Some(format!("Approval required on {}", view.this_machine.name)),
        detail: Some(PickerDetail::Text(format!("{change}. {from}."))),
        detail_wraps: true,
        detail_repeats_row: true,
        badge: Some(PickerBadge {
            text: change,
            tone: PickerBadgeTone::Warning,
        }),
        preview: Some(from),
        selection_verb: Some("review"),
        ..PickerItem::new(
            setting.label.clone(),
            ConfigRow::Sync(SyncRow::Answer { key }).encode(),
        )
    })
}

/// The row that opens `/config`.
fn settings_item() -> PickerItem {
    PickerItem {
        detail_wraps: true,
        selection_verb: Some("open"),
        ..PickerItem::new(
            "Settings".into(),
            ConfigRow::Sync(SyncRow::Settings).encode(),
        )
    }
}

/// `row` while what syncs can't be read, for the reason `why`.
fn unreadable(row: PickerItem, why: &str) -> PickerItem {
    PickerItem {
        badge: Some(PickerBadge {
            text: "Can't be read".into(),
            tone: PickerBadgeTone::Warning,
        }),
        detail: Some(PickerDetail::Text(why.to_owned())),
        ..row
    }
}

/// The row that opens `/config`, with what there is to settle there: the
/// most pressing kind on the row, all of them below the list.
fn settings_row(view: &View) -> PickerItem {
    let row = settings_item();
    let settings = match view.settings() {
        Ok(settings) => settings,
        Err(why) => return unreadable(row, &why.to_string()),
    };
    let mut kinds: BTreeMap<Attention, Vec<String>> = BTreeMap::new();
    for setting in settings {
        match Attention::of(&setting.standing) {
            // Listed on their own.
            None | Some(Attention::Approval | Attention::Undecided) => {}
            Some(kind) => kinds.entry(kind).or_default().push(setting.label),
        }
    }
    let all: Vec<_> = (kinds.iter())
        .map(|(kind, labels)| format!("{}: {}.", kind.label(), labels.join(", ")))
        .collect();
    let first = kinds.into_iter().next();
    PickerItem {
        preview: first.as_ref().map(|(_, labels)| labels.join(", ")),
        badge: first.map(|(kind, _)| kind.badge()),
        detail: (!all.is_empty()).then(|| PickerDetail::Text(all.join(" "))),
        ..row
    }
}

/// Those of `names` that aren't connected now.
pub(super) fn away(view: &View, names: &[String]) -> Vec<String> {
    (view.linked().iter())
        .filter(|machine| names.contains(&machine.name) && !is_near(machine))
        .map(|machine| machine.name.clone())
        .collect()
}

/// Asks how to stop. Links stay in each case.
fn stop_choice(view: &View) -> anyhow::Result<InlineChoice> {
    let this = &view.this_machine.name;
    let others = view.others();
    let others_go_on = match others.as_slice() {
        [] => String::new(),
        [one] => format!(". {one} goes on syncing"),
        others => format!(". {} go on syncing", and_list(others.iter().cloned())),
    };
    let mut options = vec![InlineChoiceOption::available(
        HERE,
        'w',
        format!("Stop on {this}"),
        format!("Keeps its current settings{others_go_on}"),
    )];
    if !others.is_empty() {
        let away = away(view, &others);
        let mut detail = "Each keeps its current settings".to_owned();
        match away.as_slice() {
            [] => {}
            [one] => detail.push_str(&format!(". {one} is asked once it is online")),
            away => detail.push_str(&format!(
                ". {} are asked once they are online",
                and_list(away.iter().cloned())
            )),
        }
        let all = std::iter::once(this).chain(&others).cloned();
        options.push(InlineChoiceOption::available(
            EVERYWHERE,
            'a',
            format!("Stop on {}", and_list(all)),
            detail,
        ));
    }
    let restore = format!("Stop on {this} and restore previous settings");
    match view.restore() {
        Ok(allows) => {
            let allows: String = allows.iter().map(|allows| format!("{allows} ")).collect();
            let detail = format!(
                "Puts back the values that syncing replaced here. {allows}Values given to other \
                 machines stay there{others_go_on}"
            );
            options.push(InlineChoiceOption::available(RESTORE, 'r', restore, detail));
        }
        Err(NoRestore::Expired) => {}
        Err(why @ (NoRestore::Unreadable(_) | NoRestore::UpdateRequired)) => {
            let detail = format!("Not now: {why}");
            options.push(InlineChoiceOption::unavailable(
                RESTORE, 'r', restore, detail,
            ));
        }
    }
    InlineChoice::new(
        "Stop syncing settings?",
        "The machines stay linked.",
        options,
    )
}
