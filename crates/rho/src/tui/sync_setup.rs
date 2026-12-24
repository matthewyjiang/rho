//! Turning syncing on in `/machines`: the question, then the page of what is
//! left to choose here. A person's yes turns syncing on at once and changes
//! no setting that differs; each answer after it takes effect by itself.
//! What is left is always the daemon's answer, so a person who leaves goes on
//! from the row in `/machines` that says so.

use rho_protocol::{LinkState, LinkedMachine};

use super::{
    config_row::ConfigRow,
    daemon_requests::SyncChange,
    machines::MachineRow,
    picker::{align_badges, PickerDetail},
    settings_screen::ConfigPage,
    sync_machines::{away, SyncRow},
    sync_state::{sharing_allows, Attention, SyncReading},
    App, Entry, InlineChoice, InlineChoicePending, PickerBadge, PickerBadgeTone, PickerItem,
    UiPicker,
};
use crate::{
    app::{
        machines_cli::and_list,
        machines_sync::{is_near, Setting, Standing, Syncs, View},
    },
    presentation::label::plural,
};
};

/// Whether syncing is being turned on, or the rest of the settings shared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SetUp {
    #[default]
    Settled,
    Starts,
    Shares,
}

impl App {
    /// `Set up…`: asks whether to sync, over the open page.
    pub(super) fn ask_to_sync(&mut self) -> anyhow::Result<()> {
        let Some(view) = (self.daemon_settings.as_ref()).and_then(|settings| settings.sync())
        else {
            return Ok(());
        };
        let this = view.this_machine.name.clone();
        let text = match question_text(view) {
            Ok(_) if view.linked().is_empty() => {
                self.set_status("link another machine first");
                return Ok(());
            }
            Ok(text) => text,
            Err(why) => {
                self.show_settings_error(format!("could not sync {this}: {why}"));
                return Ok(());
            }
        };
        // The text tells of the sharing only where this machine is the first.
        let shown = match view.others().is_empty() {
            true => view.unshared().unwrap_or_default(),
            false => Vec::new(),
        };
        let choice = InlineChoice::confirm(
            format!("Sync settings on {this}?"),
            text,
            "sync",
            /*hints*/ Vec::new(),
        );
        self.open_choice_over_picker(
            choice,
            InlineChoicePending::SyncStart(shown),
            "sync settings?",
        )
    }

    /// The yes to [`Self::ask_to_sync`].
    pub(super) fn turn_sync_on(&mut self, shown: Vec<Setting>, parent: Option<Box<UiPicker>>) {
        self.restore_choice_parent_picker(parent);
        self.set_up(SyncChange::Start(shown), SetUp::Starts);
        self.open_config_page(ConfigPage::SyncSetup);
    }

    /// Opens what is left to choose.
    pub(super) fn finish_set_up(&mut self) {
        if let Some(view) = self.syncing().cloned() {
            // What failed is followed the next time.
            let _ =
                (self.info.session.daemon).change_sync(SyncChange::FollowTheSame(Box::new(view)));
        }
        self.open_config_page(ConfigPage::SyncSetup);
    }

    /// Shares this machine's settings that no machine shared yet.
    pub(super) fn share_the_rest(&mut self) {
        let Some(view) = self.syncing().cloned() else {
            return;
        };
        // One of them may sync too, and would get conflicts from this.
        if let Err(why) = &view.machines {
            return self.show_settings_error(format!(
                "could not sync the other settings: {}",
                unknown_links(why)
            ));
        }
        // As the row that was chosen told of them.
        match view.unshared() {
            Ok(shown) => {
                let view = Box::new(view);
                self.set_up(SyncChange::Share { view, shown }, SetUp::Shares);
            }
            Err(why) => {
                return self
                    .show_settings_error(format!("could not sync the other settings: {why}"));
            }
        }
        self.refresh_open_config_page();
    }

    fn set_up(&mut self, change: SyncChange, runs: SetUp) {
        match self.info.session.daemon.change_sync(change) {
            Ok(()) => self.sync_set_up = runs,
            Err(error) => self.show_settings_error(format!("could not sync settings: {error}")),
        }
    }

    /// Takes in how this machine stands after [`Self::set_up`], and why it
    /// stopped if it did.
    pub(super) fn show_set_up(&mut self, view: Option<Box<View>>, failure: Option<String>) {
        self.sync_set_up = SetUp::Settled;
        if let Some(view) = view {
            self.take_sync_reading(SyncReading::Read(view));
        }
        self.refresh_open_config_page();
        let syncs = self.syncing().is_some();
        let Some(view) = (self.daemon_settings.as_ref()).and_then(|settings| settings.sync())
        else {
            return;
        };
        let this = &view.this_machine.name;
        match failure {
            None if syncs => self.set_status(format!("{this} syncs settings")),
            None => {}
            Some(why) if syncs => {
                self.show_settings_error(format!("{this} syncs settings, but {why}"));
            }
            Some(why) => self.insert_entry(&Entry::Error(format!("could not sync {this}: {why}"))),
        }
    }

    /// What is left to choose before every setting syncs here; `None` once
    /// nothing is.
    pub(super) fn sync_setup_picker(&self) -> Option<UiPicker> {
        let view = self.daemon_settings.as_ref()?.sync()?;
        let this = &view.this_machine.name;
        let says = |text: String| {
            UiPicker::config(format!("Sync {this}"), Vec::new())
                .with_empty_message(text)
                .with_confirm_verb("close")
        };
        match self.sync_set_up {
            SetUp::Settled => {}
            SetUp::Shares => return Some(says(format!("Sharing {this}'s settings…"))),
            SetUp::Starts => return Some(says(waiting_text(view))),
        }
        if !view.is_syncing() {
            return None;
        }
        let left = match Left::of(view) {
            Ok(left) => left,
            Err(why) => return Some(says(format!("Can't read the settings: {why}"))),
        };
        if left.settings.is_empty() && left.unshared == 0 {
            return None;
        }
        let mut rows: Vec<_> = (left.settings.iter())
            .filter_map(|setting| choice_row(this, setting))
            .collect();
        align_badges(&mut rows);
        let title = match rows.len() {
            0 => format!("Sync {this}"),
            count => format!("Sync {this} · {count} to choose"),
        };
        // An empty heading sets these apart, as they are about all settings.
        let apart = Some(String::new());
        // Alone, it would share with a careless Enter.
        let later = rows.is_empty().then(|| later_row(view));
        let about_all = [later, share_row(view, left.unshared), Some(stop_row(view))];
        rows.extend(about_all.into_iter().flatten().map(|row| PickerItem {
            section: apart.clone(),
            ..row
        }));
        Some(UiPicker::config(title, rows))
    }
}

/// What turning syncing on waits for.
fn waiting_text(view: &View) -> String {
    let this = &view.this_machine.name;
    let missing = view.missing();
    if missing.is_empty() {
        return format!("Syncing {this}'s settings…");
    }
    let away = away(view, &missing);
    let mut said = format!(
        "Waiting for settings from {}. ",
        and_list(missing.into_iter())
    );
    match away.as_slice() {
        [] => {}
        [one] => said.push_str(&format!("{one} sends them once it is online. ")),
        away => said.push_str(&format!(
            "{} send them once they are online. ",
            and_list(away.iter().cloned())
        )),
    }
    said + &format!("{this} goes on syncing when you close this.")
}

/// What a person has left to do before every setting syncs here.
struct Left {
    /// The settings that wait for an answer, the conflicts and approvals too.
    settings: Vec<Setting>,
    /// How many settings no machine shared yet.
    unshared: usize,
}

impl Left {
    fn of(view: &View) -> Result<Self, String> {
        let mut settings = view.settings().map_err(|why| why.to_string())?;
        settings.retain(|setting| match setting.standing {
            Standing::Undecided { .. } | Standing::Conflict { .. } | Standing::Approval { .. } => {
                // One this rho doesn't know can't be answered here.
                setting.key().is_some()
            }
            Standing::NotShared
            | Standing::Same
            | Standing::Override { .. }
            | Standing::Waiting { .. } => false,
        });
        Ok(Self {
            settings,
            unshared: unshared(view)?,
        })
    }
}

/// How many settings of this machine no machine shared yet.
fn unshared(view: &View) -> Result<usize, String> {
    (view.unshared())
        .map(|settings| settings.len())
        .map_err(|why| why.to_string())
}

/// The row in `/machines` that goes on with a setup that isn't finished:
/// settings nobody chose about since this machine joined, or that no machine
/// shared yet. `None` when it is, or can't be told.
pub(super) fn unfinished_row(view: &View) -> Option<PickerItem> {
    let left = Left::of(view).ok()?;
    let undecided = (left.settings.iter())
        .any(|setting| matches!(setting.standing, Standing::Undecided { .. }));
    if !undecided && left.unshared == 0 {
        return None;
    }
    let text = if undecided {
        format!("{} to choose", left.settings.len())
    } else if view.missing().is_empty() {
        format!("{} not synced yet", left.unshared)
    } else {
        format!(
            "Waiting for settings from {}",
            and_list(view.missing().into_iter())
        )
    };
    Some(PickerItem {
        badge: Some(PickerBadge {
            text: text.clone(),
            tone: PickerBadgeTone::Warning,
        }),
        detail: Some(PickerDetail::Text(format!("{text}."))),
        detail_wraps: true,
        detail_repeats_row: true,
        selection_verb: Some("open"),
        ..PickerItem::new(
            "Finish sync setup".into(),
            ConfigRow::Sync(SyncRow::Finish).encode(),
        )
    })
}

/// The row of one setting that waits for an answer, with the values to
/// choose between.
fn choice_row(this: &str, setting: &Setting) -> Option<PickerItem> {
    let values = match &setting.standing {
        Standing::Undecided { here, shared, .. } => {
            format!("{this}: {here} · shared: {shared}")
        }
        Standing::Approval {
            here,
            proposed,
            from,
            ..
        } => format!("{this}: {here} · {from}: {proposed}"),
        Standing::Conflict { sides, .. } => (sides.iter())
            .map(|side| format!("{}: {}", side.machines.join(", "), side.text))
            .collect::<Vec<_>>()
            .join(" · "),
        Standing::NotShared
        | Standing::Same
        | Standing::Override { .. }
        | Standing::Waiting { .. } => return None,
    };
    let kind = Attention::of(&setting.standing)?;
    Some(PickerItem {
        // The title says what an undecided one waits for.
        badge: (kind != Attention::Undecided).then(|| kind.badge()),
        // The row may cut the values off.
        detail: Some(PickerDetail::Text(format!("{values}."))),
        detail_wraps: true,
        detail_repeats_row: true,
        preview: Some(values),
        selection_verb: Some("choose"),
        ..PickerItem::new(
            setting.label.clone(),
            ConfigRow::Sync(SyncRow::Answer {
                key: setting.key()?.clone(),
            })
            .encode(),
        )
    })
}

/// The row that leaves the rest of the settings as they are.
fn later_row(view: &View) -> PickerItem {
    let this = &view.this_machine.name;
    let mut detail = not_taken(view);
    detail.push(format!(
        "{this} goes on syncing. Finish sync setup in /machines opens this again."
    ));
    PickerItem {
        detail: Some(PickerDetail::Text(detail.join(" "))),
        detail_wraps: true,
        selection_verb: Some("close"),
        ..PickerItem::new(
            "Not now".into(),
            ConfigRow::Machine(MachineRow::Close { of: "later".into() }).encode(),
        )
    }
}

/// Why the settings of machines that sync aren't here, a sentence for each
/// reason.
fn not_taken(view: &View) -> Vec<String> {
    let this = &view.this_machine.name;
    let (refused, missing) = (view.refused(), view.missing());
    let mut said = Vec::new();
    if !refused.is_empty() {
        let its = if refused.len() == 1 { "its" } else { "their" };
        let names = and_list(refused.into_iter());
        said.push(format!(
            "{this} restricts {names}, so {its} settings aren't taken here."
        ));
    }
    if !missing.is_empty() {
        let names = and_list(missing.into_iter());
        said.push(format!("The settings from {names} aren't here yet."));
    }
    said
}

fn share_row(view: &View, unshared: usize) -> Option<PickerItem> {
    if unshared == 0 {
        return None;
    }
    let this = &view.this_machine.name;
    let mut why = not_taken(view);
    let (label, mut detail) = if why.is_empty() {
        (
            format!("Sync the other {}", plural(unshared, "setting")),
            format!("Shares {this}'s values. None of them changes here."),
        )
    } else {
        why.push(format!(
            "{this}'s {} the shared ones. A machine with a different value keeps it \
             until a person chooses; no machine changes now.",
            match unshared {
                1 => "value becomes".to_owned(),
                count => format!("{count} values become"),
            }
        ));
        (
            format!("Share {this}'s {}", plural(unshared, "setting")),
            why.join(" "),
        )
    };
    for allows in sharing_allows(view, &view.unshared().unwrap_or_default()) {
        detail.push_str(&format!(" {allows}"));
    }
    Some(PickerItem {
        detail: Some(PickerDetail::Text(detail)),
        detail_wraps: true,
        selection_verb: Some("sync"),
        ..PickerItem::new(label, ConfigRow::Sync(SyncRow::Share).encode())
    })
}

/// The row that asks how to stop.
pub(super) fn stop_row(view: &View) -> PickerItem {
    let mut machines = vec![view.this_machine.name.clone()];
    machines.extend(view.others());
    let mut detail = format!(
        "Syncing {}: {}.",
        plural(machines.len(), "machine"),
        machines.join(", ")
    );
    if view.can_restore() {
        detail.push_str(" Stopping can restore the previous settings.");
    }
    PickerItem {
        detail: Some(PickerDetail::Text(detail)),
        detail_wraps: true,
        selection_verb: Some("stop"),
        ..PickerItem::new(
            "Stop syncing…".into(),
            ConfigRow::Sync(SyncRow::Stop).encode(),
        )
    }
}

/// Who syncs, and what a yes does, as the question's lines.
fn question_text(view: &View) -> Result<String, String> {
    let this = &view.this_machine.name;
    let machines = (view.machines.as_ref()).map_err(|why| unknown_links(why))?;
    let names = machines.iter().map(|machine| machine.name.chars().count());
    let width = names.max().unwrap_or(0) + 2;
    let mut lines = vec!["Experimental. Keeps settings the same on your machines.".to_owned()];
    let first = view.others().is_empty();
    let unshared = view.unshared().map_err(|why| why.to_string())?;
    // Above the machines, as a short terminal shows the first lines only.
    if first {
        let settings = plural(unshared.len(), "setting");
        lines.push(format!(
            "{this}'s {settings} become the shared ones. Nothing changes on any machine now."
        ));
        lines.extend(sharing_allows(view, &unshared));
    }
    lines.extend(
        machines
            .iter()
            .map(|machine| format!("  {:<width$}{}", machine.name, machine_state(view, machine))),
    );
    if first {
        let next: Vec<_> = (view.could_join())
            .map(|machine| machine.name.clone())
            .collect();
        if !next.is_empty() {
            lines.push(format!(
                "Then set up {} in /machines there.",
                and_list(next.into_iter())
            ));
        }
        let unknown: Vec<_> = (machines.iter())
            .filter(|machine| view.syncs(&machine.identity.id) == Syncs::Unknown)
            .map(|machine| machine.name.as_str())
            .collect();
        if !unknown.is_empty() {
            let syncs = if unknown.len() == 1 { "syncs" } else { "sync" };
            lines.push(format!(
                "If {} {syncs} already, settings that differ there become conflicts.",
                unknown.join(" or ")
            ));
        }
    } else {
        lines.push("Settings that differ stay as they are until you choose.".to_owned());
    }
    lines.extend((view.restricted()).map(|machine| {
        let when = match view.syncs(&machine.identity.id) {
            Syncs::Yes => "",
            Syncs::No | Syncs::NeedsUpdate | Syncs::Unknown => " once it syncs",
        };
        format!(
            "{} is a restricted link: it receives these settings too{when}, but its own \
             aren't taken here.",
            machine.name
        )
    }));
    lines.extend((view.restricted_by()).map(|machine| {
        format!(
            "{} restricts {this}, so it doesn't take {this}'s settings.",
            machine.name
        )
    }));
    Ok(lines.join("\n"))
}

fn unknown_links(why: &str) -> String {
    format!("can't read which machines are linked: {why}")
}

fn machine_state(view: &View, machine: &LinkedMachine) -> &'static str {
    match view.syncs(&machine.identity.id) {
        Syncs::Yes => "Syncing",
        Syncs::No => "Not syncing",
        Syncs::NeedsUpdate => "Rho update required",
        Syncs::Unknown if is_near(machine) => "Not known",
        Syncs::Unknown if matches!(machine.state, LinkState::Asleep { .. }) => "Not known, asleep",
        Syncs::Unknown => "Not known, not connected",
    }
}
