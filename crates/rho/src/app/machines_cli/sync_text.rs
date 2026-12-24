//! How `rho machines sync` words what it prints, in the words of Rho UI and
//! `/config`. Pure: what syncs, how each setting stands and what an answer
//! changes come from [`machines_sync`](crate::app::machines_sync).

use rho_protocol::{methods::SharedMoved, DaemonId, LinkState, LinkedMachine};
use serde::Serialize;

use super::{
    could_not_say,
    text::{and_list, link_state, Clock},
};
use crate::app::machines_sync::{
    is_near, restricted_here, restricted_there, Allows, Counts, Decision, Outcome, Setting,
    Standing, Syncs, Unreadable, View, Waiting,
};

/// Whether settings sync, as `rho machines` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum SyncState {
    Off {
        /// The linked machines that sync without this one.
        machines: Vec<DaemonId>,
    },
    On {
        /// The machines that sync, this one too, even while they sleep.
        machines: Vec<DaemonId>,
        /// Absent while this machine's settings can't be read.
        #[serde(flatten)]
        counts: Option<Counts>,
    },
}

impl SyncState {
    pub(super) fn of(view: &View) -> Self {
        let machines = view.setup().machines.iter();
        let machines = machines.map(|m| m.writer.machine.clone()).collect();
        if !view.is_syncing() {
            return Self::Off { machines };
        }
        Self::On {
            machines,
            counts: view.counts().ok(),
        }
    }

    /// The line `rho machines` adds under this machine.
    pub(super) fn here(&self) -> String {
        let Self::On { counts, .. } = self else {
            return "not syncing settings; see `rho machines sync` (experimental)".to_owned();
        };
        let Some(counts) = counts else {
            return "syncing settings, but can't read them; see `rho machines sync`".to_owned();
        };
        let waiting: Vec<_> = [
            (counts.undecided, "to choose", "to choose"),
            (counts.approvals, "approval required", "approvals required"),
            (counts.conflicts, "conflict", "conflicts"),
            (counts.overrides, "override", "overrides"),
            (counts.pending, "pending", "pending"),
        ]
        .into_iter()
        .filter(|(count, ..)| *count > 0)
        .map(|(count, one, more)| counted(count, one, more))
        .collect();
        match waiting.as_slice() {
            [] => "syncing settings".to_owned(),
            waiting => format!("syncing settings: {}", waiting.join(", ")),
        }
    }

    /// The line it adds under the linked machine `id`.
    pub(super) fn there(&self, id: &DaemonId) -> Option<String> {
        let (Self::On { machines, .. } | Self::Off { machines }) = self;
        (machines.contains(id)).then(|| "syncing settings".to_owned())
    }
}

/// `1 conflict`, `2 conflicts`.
pub(super) fn counted(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

/// What `rho machines sync` prints: who syncs, then what waits here; why
/// not, when this machine's settings can't be read.
pub(super) fn status(view: &View) -> Result<String, String> {
    if !view.is_syncing() {
        return Ok(format!(
            "not syncing (experimental)\n{}start with `rho machines sync start`, or `rho machines sync join` if another machine syncs already\n",
            needs_update(view)
        ));
    }
    let settings = view.settings().map_err(|why| {
        format!("{why}; stop syncing with `rho machines sync stop`, which works all the same")
    })?;
    let this = &view.this_machine.name;
    let names: Vec<_> = std::iter::once(this.clone()).chain(view.others()).collect();
    let mut text = format!(
        "syncing {}: {}\n{}",
        counted(names.len(), "machine", "machines"),
        names.join(", "),
        needs_update(view)
    );
    let (mut undecided, mut approvals, mut conflicts, mut overrides, mut pending) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for setting in settings {
        let label = setting.label.clone();
        match &setting.standing {
            Standing::Same | Standing::NotShared => {}
            Standing::Undecided { here, shared, .. } => {
                undecided.push((label, format!("{here} · shared: {shared}")));
            }
            Standing::Approval {
                here,
                proposed,
                from,
                ..
            } => approvals.push((label, format!("{here} → {proposed}, from {from}"))),
            Standing::Conflict { sides, .. } => {
                let sides: Vec<_> = (sides.iter())
                    .map(|side| format!("{}: {}", side.machines.join(", "), side.text))
                    .collect();
                conflicts.push((label, sides.join(" · ")));
            }
            Standing::Override { here, shared, .. } => {
                overrides.push((label, format!("{here} · shared: {shared}")));
            }
            Standing::Waiting { shared, why, .. } => {
                pending.push((label, format!("{shared}: {}", why.text(this))));
            }
        }
    }
    let chosen = overrides.len();
    let groups = [
        (format!("to choose on {this}"), undecided),
        (format!("approval required on {this}"), approvals),
        ("conflict".to_owned(), conflicts),
        (format!("override on {this}"), overrides),
        (format!("pending on {this}"), pending),
    ];
    let listed: usize = groups.iter().map(|(_, rows)| rows.len()).sum();
    let width = widest(
        groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .map(|(label, _)| label.as_str()),
    );
    for (heading, rows) in groups {
        if rows.is_empty() {
            continue;
        }
        text.push_str(&heading);
        text.push('\n');
        for (label, said) in rows {
            text.push_str(&row(&label, &said, width));
        }
    }
    if listed > 0 {
        // A person chose the overrides: nothing about them is wrong.
        let what = match listed == chosen {
            true => "change",
            false => "resolve",
        };
        text.push_str(&format!("{what} these with `rho machines sync review`\n"));
    }
    let left_out = left_out(view);
    if !left_out.is_empty() {
        text.push_str(&left_out);
        text.push_str("sync them from here with `rho machines sync start`\n");
    }
    Ok(text)
}

/// How many settings no change came for, if any, and why another machine
/// may sync them all the same.
pub(super) fn left_out(view: &View) -> String {
    let unshared = view.unshared().map_or(0, |settings| settings.len());
    if unshared == 0 {
        return String::new();
    }
    let mut text = format!(
        "{} not synced yet\n",
        counted(unshared, "setting", "settings")
    );
    let missing = view.missing();
    let missing_none = missing.is_empty();
    if !missing_none {
        text.push_str(&format!(
            "{}; those that differ there become conflicts once they are\n",
            not_here(missing)
        ));
    }
    let all_came = missing_none && !view.others().is_empty();
    if all_came || !view.refused().is_empty() {
        text.push_str(&format!(
            "{}; one that another machine syncs becomes a conflict where the values differ\n",
            not_taken(view)
        ));
    }
    text
}

/// What sharing `settings` lets agents do on the other machines, one line
/// for the value and one for that.
pub(super) fn sharing_allows(view: &View, settings: &[Setting]) -> String {
    (view.sharing_allows(settings).into_iter())
        .map(|(label, value, line)| format!("{label}: {value}\n  {value}: {line}\n"))
        .collect()
}

/// What sharing the `unshared` settings no machine shared yet does, above
/// the question whether to.
pub(super) fn sharing(view: &View, unshared: &[Setting]) -> String {
    let this = &view.this_machine.name;
    let mut text = format!(
        "{this}'s {} shared ones; a machine with other values keeps them until you choose\n",
        counted(unshared.len(), "setting becomes the", "settings become the")
    );
    text.push_str(&sharing_allows(view, unshared));
    let missing = view.missing();
    if !missing.is_empty() {
        text.push_str(&format!("{}\n", not_here(missing)));
    }
    let refused = view.refused();
    if !refused.is_empty() {
        text.push_str(&format!(
            "{this} restricts {}, so it takes no settings from there\n",
            and_list(refused.into_iter())
        ));
    }
    text
}

/// `mac syncs, but its settings aren't here yet`.
fn not_here(missing: Vec<String>) -> String {
    let (sync, their) = match missing.len() {
        1 => ("syncs", "its"),
        _ => ("sync", "their"),
    };
    let missing = and_list(missing.into_iter());
    format!("{missing} {sync}, but {their} settings aren't here yet")
}

/// The line above the question that turns syncing on: who syncs already, as
/// far as this machine knows, and what becomes of settings that `differ`.
pub(super) fn who_syncs(view: &View, differ: &str) -> String {
    let others = view.others();
    if others.is_empty() {
        return differ.to_owned();
    }
    let sync = if others.len() == 1 { "syncs" } else { "sync" };
    format!("{} {sync} already; {differ}", and_list(others.into_iter()))
}

/// Who syncs with this machine now, and how their settings compare.
pub(super) fn joined(view: &View) -> Result<String, Unreadable> {
    let this = &view.this_machine.name;
    let mut synced = view.arrived();
    if synced.is_empty() {
        return Ok(format!("syncing {this}\n"));
    }
    let settings = view.settings()?;
    if (settings.iter()).all(|setting| setting.standing == Standing::NotShared) {
        return Ok(format!(
            "{this} syncs with {}; no settings are shared yet\n",
            and_list(synced.into_iter())
        ));
    }
    synced.push(this.clone());
    let same = (settings.iter()).filter(|setting| setting.standing == Standing::Same);
    let mut text = format!(
        "synced: {}\n{}",
        synced.join(", "),
        counted(same.count(), "matching setting", "matching settings")
    );
    match settings.iter().filter(|setting| setting.waits()).count() {
        0 => {}
        1 => text.push_str(", 1 differs"),
        differ => text.push_str(&format!(", {differ} differ")),
    }
    text.push('\n');
    Ok(text)
}

/// What is left on this machine once syncing is on, and how to go on;
/// nothing when nothing is.
pub(super) fn left(view: &View) -> Result<String, Unreadable> {
    let this = &view.this_machine.name;
    let mut text = String::new();
    let waits = view.settings()?.iter().filter(|s| s.waits()).count();
    if waits > 0 {
        text.push_str(&format!(
            "{} left on {this}; go on with `rho machines sync review`\n",
            counted(waits, "setting", "settings")
        ));
    }
    let left_out = left_out(view);
    if !left_out.is_empty() {
        text.push_str(&left_out);
        text.push_str("sync them from here with `rho machines sync start`\n");
    } else if !view.missing().is_empty() {
        text.push_str(&format!("{}\n", not_here(view.missing())));
    }
    Ok(text)
}

/// What a person who leaves needs to know: whether this machine syncs, what
/// is left, and how to go back.
pub(super) fn on_leaving(view: &View) -> String {
    let this = &view.this_machine.name;
    if !view.is_syncing() {
        return format!("{this} isn't syncing\n");
    }
    let left = left(view).unwrap_or_else(|why| format!("{why}\n"));
    let back = match view.can_restore() {
        true => format!("`rho machines sync stop --restore` stops syncing and restores the values it replaced on {this}\n"),
        false => String::new(),
    };
    format!("stopped asking; {this} keeps syncing, and answers already given stay\n{left}{back}")
}

/// The connected machines whose rho can't sync, if any.
pub(super) fn needs_update(view: &View) -> String {
    outdated(view).map_or_else(String::new, |outdated| outdated + "\n")
}

fn outdated(view: &View) -> Option<String> {
    let outdated = (view.linked().iter())
        .filter(|machine| view.syncs(&machine.identity.id) == Syncs::NeedsUpdate);
    let names: Vec<_> = outdated.map(|machine| machine.name.clone()).collect();
    (!names.is_empty()).then(|| format!("Rho update required on {}", and_list(names.into_iter())))
}

/// Whether settings that differ on `machine` become conflicts if it turns
/// out to sync: not where neither takes the other's.
pub(crate) fn may_conflict(view: &View, machine: &LinkedMachine) -> bool {
    view.syncs(&machine.identity.id) == Syncs::Unknown
        && !(restricted_here(machine) && restricted_there(machine))
}

/// A line for each linked machine that hasn't said whether it syncs,
/// where that leads to conflicts.
pub(super) fn cannot_tell(view: &View) -> String {
    let silent = view.linked().iter().filter(|machine| {
        !matches!(machine.state, LinkState::Online { .. }) && may_conflict(view, machine)
    });
    silent
        .map(|machine| {
            format!(
                "can't tell whether {} syncs already, as it isn't online; if it does, settings that differ become conflicts\n",
                machine.name
            )
        })
        .collect()
}

/// Why no change came for a setting, though every machine's are here.
fn not_taken(view: &View) -> String {
    let mut text = "no machine shared them yet, or they came by way of one this machine restricts or isn't linked with".to_owned();
    let restricted: Vec<_> = view.restricted().map(|m| m.name.clone()).collect();
    if !restricted.is_empty() {
        text.push_str(&format!(
            "; it restricts {} (see `rho machines allow`)",
            and_list(restricted.into_iter())
        ));
    }
    text
}

/// The labels' column, two spaces past the longest.
pub(super) fn widest<'a>(labels: impl Iterator<Item = &'a str>) -> usize {
    labels.map(|label| label.chars().count()).max().unwrap_or(0) + 2
}

fn row(label: &str, said: &str, width: usize) -> String {
    let row = format!("  {label:<width$}{said}");
    format!("{}\n", row.trim_end())
}

/// What a restricted link means for the settings, a sentence without its
/// period for each linked machine that restricts this one or is restricted
/// here.
pub(crate) fn restrictions(view: &View) -> Vec<String> {
    let this = &view.this_machine.name;
    let said = view.linked().iter().filter_map(|machine| {
        let name = &machine.name;
        let when = match view.syncs(&machine.identity.id) {
            Syncs::Yes => "",
            Syncs::No | Syncs::NeedsUpdate | Syncs::Unknown => " once it syncs",
        };
        match (restricted_here(machine), restricted_there(machine)) {
            (true, true) => Some(format!("{name} and {this} restrict each other: {name} is sent these settings too{when}, but neither takes the other's")),
            (true, false) => Some(format!("{name} is a restricted link: it receives these settings too{when}, but its own aren't taken here")),
            (false, true) => Some(format!("{name} restricts {this}, so it doesn't take {this}'s settings")),
            (false, false) => None,
        }
    });
    said.collect()
}

/// Why there is no machine to join, and what a person does.
pub(super) fn nobody_to_join(view: &View, clock: &Clock) -> String {
    let away = view.linked().iter().filter(|machine| !is_near(machine));
    let away = away.map(|machine| {
        format!(
            "{} is {}",
            machine.name,
            link_state(&machine.state, &machine.name, clock)
        )
    });
    format!(
        "{}; run `rho machines sync join` again once one that syncs is online",
        and_list(away.chain(outdated(view)))
    )
}

/// The question about `setting`, without its choices, and what each value
/// would allow here beyond what it says itself; `None` when nothing waits.
pub(super) fn review(setting: &Setting, this: &str) -> Option<String> {
    let label = &setting.label;
    // This machine's value, where a choice uses it on all machines.
    let ours = |here| (here, &Allows::Nothing, setting.here_allows.as_ref());
    let (mut text, values) = match &setting.standing {
        Standing::NotShared | Standing::Same => return None,
        Standing::Undecided {
            here,
            shared,
            allows,
        } => (
            format!("{label}: {here} on {this}; shared: {shared}"),
            vec![ours(here), (shared, allows, None)],
        ),
        Standing::Approval {
            here,
            proposed,
            from,
            allows,
        } => (
            format!("{label}: {here} → {proposed}, from {from}"),
            vec![(proposed, allows, None)],
        ),
        Standing::Conflict { here: None, .. } => {
            let why = Waiting::Update.text(this);
            (format!("{label}: conflict; {why}"), Vec::new())
        }
        Standing::Conflict {
            here: Some(here),
            sides,
        } => (
            format!("{label}: conflict; {here} on {this}\n  set on different machines while they were apart"),
            (sides.iter())
                .map(|side| (&side.text, &side.allows, side.allows_elsewhere.as_ref()))
                .collect(),
        ),
        Standing::Override {
            here,
            shared,
            allows,
        } => (
            format!("{label}: {here}, {this}'s override; shared: {shared}"),
            vec![ours(here), (shared, allows, None)],
        ),
        Standing::Waiting {
            here,
            shared,
            why,
            allows,
        } => {
            let why = why.text(this);
            let text = match here {
                Some(here) => format!("{label}: {here} on {this}; shared: {shared}; {why}"),
                None => format!("{label}: shared: {shared}; {why}"),
            };
            let values = here.iter().map(ours).chain([(shared, allows, None)]);
            (text, values.collect())
        }
    };
    for (value, allows, elsewhere) in values {
        if let Some(line) = elsewhere {
            text.push_str(&format!("\n  {value}: {line}"));
        }
        match allows {
            Allows::Nothing => {}
            Allows::More(lines) => {
                for line in lines {
                    text.push_str(&format!("\n  {value}: {line}"));
                }
            }
            Allows::Unusable if matches!(setting.standing, Standing::Waiting { .. }) => {}
            Allows::Unusable => {
                text.push_str(&format!("\n  {this} can't use {value} as it is set up"));
            }
            Allows::Unknown => text.push_str(&format!(
                "\n  Rho update required on {this} to tell what {value} allows"
            )),
        }
    }
    Some(text)
}

/// What came of `decision` about `setting`, as the person saw it.
pub(super) fn outcome(
    setting: &Setting,
    decision: &Decision,
    outcome: &Outcome,
    this: &str,
) -> String {
    let label = &setting.label;
    let kept = match outcome {
        Outcome::Done => String::new(),
        Outcome::KeptHere { here } => format!("; {this} keeps {here} as its override"),
        Outcome::NeedsAnswer => format!("; {this} still needs an answer"),
        Outcome::Waits(why) => format!("; {this} still waits: {}", why.text(this)),
        Outcome::Moved(moved) => {
            let what = match moved {
                SharedMoved::Shared => format!("{label} changed on another machine"),
                SharedMoved::Local => format!("{label} changed on {this}"),
                SharedMoved::Allows => format!("what {label} allows on {this} changed"),
                _ => format!("{label} changed"),
            };
            return format!("not done: {what} meanwhile; asking again");
        }
    };
    let shared = |value: &str| {
        if setting.may_need_approval() {
            let others = "other machines may ask for approval first, or keep an override";
            format!("{label}: {value} is the shared value now; {others}{kept}")
        } else {
            format!(
                "{label}: shared {value} with all machines; one with an override keeps it{kept}"
            )
        }
    };
    match (decision, &setting.standing) {
        (Decision::Pick(side), _) => shared(&side.text),
        (
            Decision::ShareMine,
            Standing::Undecided { here, .. }
            | Standing::Override { here, .. }
            | Standing::Waiting {
                here: Some(here), ..
            },
        ) => shared(here),
        (
            Decision::KeepMine,
            Standing::Undecided { here, .. }
            | Standing::Approval { here, .. }
            | Standing::Waiting {
                here: Some(here), ..
            },
        ) => format!("{label}: {this} keeps {here} as its override"),
        (
            Decision::KeepMine,
            Standing::Conflict {
                here: Some(here), ..
            },
        ) => {
            format!("{label}: {this} keeps {here} as its override; the conflict stays open")
        }
        (Decision::UseShared, Standing::Approval { proposed, .. }) => {
            format!("allowed {proposed} on {this}{kept}")
        }
        (
            Decision::UseShared,
            Standing::Undecided { shared, .. }
            | Standing::Override { shared, .. }
            | Standing::Waiting { shared, .. },
        ) => match outcome {
            Outcome::Done => format!("{label} is {shared} on {this} too"),
            _ => format!("{label} is still open{kept}"),
        },
        _ => format!("{label} is settled"),
    }
}

/// `could not sync {this}: {why}`.
pub(super) fn could_not_sync(this: &str, why: &str) -> anyhow::Error {
    could_not_say(&format!("sync {this}"), why)
}
