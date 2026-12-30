//! One reading of the shared setup: who syncs, and how each setting stands
//! on this machine.

use rho_protocol::{
    methods::{
        SharedEffect, SharedItem, SharedMachine, SharedSettings, SharedSetup, SharedStatus,
        SharedUnavailable, SharedValue, CONVERSATION_MODEL,
    },
    ConfigSchemaAnswer, DaemonId, DaemonIdentity, LinkState, LinkedMachine,
};
use serde::Serialize;

use super::labels::{plain, Labels, MODE};
use crate::app::machines_client::full_grant;

/// The shared setup as this machine's daemon last told it, with the
/// machines linked with this one, their names safe to write to a terminal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct View {
    pub(super) setup: SharedSetup,
    /// Whether the daemon says what a restore allows, and checks what the
    /// person saw ([`rho_protocol::methods::DaemonFeature::SharedChecks`]).
    pub(super) checks: bool,
    pub(super) labels: Labels,
    pub(crate) this_machine: DaemonIdentity,
    /// The linked machines; why they can't be read otherwise, as while the
    /// keychain that holds the links is locked.
    pub(crate) machines: Result<Vec<LinkedMachine>, String>,
}

/// One setting, or one group that changes together, on this machine.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Setting {
    pub(super) item: SharedItem,
    pub(crate) label: String,
    pub(crate) standing: Standing,
    /// What this machine's own value lets agents do on the others, when it
    /// is a looser permission mode than a shared one, or none is shared: to
    /// be said wherever a person can use it on all machines.
    pub(crate) here_allows: Option<String>,
}

/// How a setting stands here. The texts say what differs, no more.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Standing {
    /// No machine shared it yet, so each keeps its own.
    NotShared,
    /// This machine has the shared value.
    Same,
    /// The two differ since this machine joined, and nobody chose yet: it
    /// keeps its own until a person does.
    Undecided {
        here: String,
        shared: String,
        allows: Allows,
    },
    /// This machine has a value of its own, as a person chose.
    Override {
        here: String,
        shared: String,
        allows: Allows,
    },
    /// Changed in two places; every machine keeps its value until a person
    /// picks one.
    Conflict {
        /// Absent when this rho doesn't know the setting.
        here: Option<String>,
        sides: Vec<Side>,
    },
    /// Another machine's change that only a person here can let in.
    Approval {
        here: String,
        proposed: String,
        from: String,
        allows: Allows,
    },
    /// The shared value can't be used here yet.
    Waiting {
        /// Absent when this rho doesn't know the setting.
        here: Option<String>,
        shared: String,
        why: Waiting,
        allows: Allows,
    },
}

/// What using a value would let agents do on this machine, as its daemon
/// worked it out.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Allows {
    /// Nothing they couldn't do before.
    Nothing,
    /// More, or something else, and what: one text for each, to follow the
    /// value. Empty when the value says it all.
    More(Vec<String>),
    /// Something this rho has no name for: it must be updated first.
    Unknown,
    /// This machine can't use the value beside its own settings, as when
    /// that would discard how its Auto classifier decides.
    Unusable,
}

/// Why this machine's settings can't be read, as a person reads it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Unreadable {
    #[error("config.toml is still being saved")]
    StillSaving,
    #[error("{0}")]
    Broken(String),
}

/// One value of a conflict, and the machines that chose it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Side {
    pub(super) value: SharedValue,
    pub(crate) text: String,
    pub(crate) machines: Vec<String>,
    /// What using it would let agents do on this machine.
    pub(crate) allows: Allows,
    /// What it lets them do on another, when it is a looser permission mode
    /// than one there and `allows` doesn't say so already.
    pub(crate) allows_elsewhere: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Waiting {
    /// This rho is too old for the setting or its state.
    Update,
    SignIn {
        provider: String,
    },
    /// The daemon could not use or save it, and says why. Trying again may
    /// work.
    Refused(String),
}

impl Waiting {
    /// Why it waits on the machine called `machine`.
    pub(crate) fn text(&self, machine: &str) -> String {
        match self {
            Self::Update => format!("Rho update required on {machine}"),
            Self::SignIn { provider } => format!("not signed in to {provider} on {machine}"),
            Self::Refused(why) => why.clone(),
        }
    }
}

/// Whether a linked machine syncs, as far as this one knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Syncs {
    Yes,
    No,
    /// It is connected, and its rho can't.
    NeedsUpdate,
    /// It hasn't said since the two connected, if they are.
    Unknown,
}

/// Whether `machine` is connected, or may be within moments.
pub(crate) fn is_near(machine: &LinkedMachine) -> bool {
    matches!(
        machine.state,
        LinkState::Online { .. } | LinkState::Connecting
    )
}

/// Whether this machine lets `machine` do less than a new link may, so it
/// takes no settings that come by way of it.
fn restricted_here(machine: &LinkedMachine) -> bool {
    full_grant(&machine.may_here).is_err()
}

/// Whether `machine` is known to let this one do less than a new link may,
/// so it takes none of this one's settings.
fn restricted_there(machine: &LinkedMachine) -> bool {
    (machine.may_there.as_ref()).is_some_and(|grant| full_grant(grant).is_err())
}

/// How many settings need a person here, by what they need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Counts {
    pub(crate) undecided: usize,
    pub(crate) approvals: usize,
    pub(crate) conflicts: usize,
    pub(crate) overrides: usize,
    pub(crate) pending: usize,
}

impl View {
    /// What a restricted link means for the settings, a sentence without its
    /// period for each linked machine that restricts this one or is restricted
    /// here.
    pub(crate) fn restrictions(&self) -> Vec<String> {
        let this = &self.this_machine.name;
        let said = self.linked().iter().filter_map(|machine| {
            let name = &machine.name;
            let when = match self.syncs(&machine.identity.id) {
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

    pub(crate) fn new(
        setup: SharedSetup,
        settings: ConfigSchemaAnswer,
        mut this_machine: DaemonIdentity,
        mut machines: Result<Vec<LinkedMachine>, String>,
    ) -> Self {
        // A machine names itself and its version: another's text here.
        this_machine.name = plain(&this_machine.name);
        for machine in machines.iter_mut().flatten() {
            machine.name = plain(&machine.name);
            machine.identity.name = plain(&machine.identity.name);
            if let LinkState::NeedsUpdate { version } = &mut machine.state {
                *version = plain(version);
            }
        }
        Self {
            setup,
            checks: false,
            labels: Labels::new(settings),
            this_machine,
            machines,
        }
    }

    /// The daemon's own records, as `--json` prints them.
    pub(crate) fn setup(&self) -> &SharedSetup {
        &self.setup
    }

    /// Whether this machine syncs.
    pub(crate) fn is_syncing(&self) -> bool {
        self.setup.writer.is_some()
    }

    /// The names of the other machines last known to sync, also before this
    /// one does. One that sleeps counts, and so does one this machine
    /// restricts.
    pub(crate) fn others(&self) -> Vec<String> {
        self.others_where(|_| true)
    }

    /// Those of [`Self::others`] whose settings haven't come since this
    /// machine began to sync, but will.
    pub(crate) fn missing(&self) -> Vec<String> {
        self.others_where(|other| !other.received && !self.restricts(other))
    }

    /// Those of [`Self::others`] this machine restricts: it takes none of
    /// their settings.
    pub(crate) fn refused(&self) -> Vec<String> {
        self.others_where(|other| self.restricts(other))
    }

    /// Those of [`Self::others`] whose settings are here: none while the
    /// links can't be read, as any may be restricted.
    pub(crate) fn arrived(&self) -> Vec<String> {
        self.others_where(|other| self.machines.is_ok() && other.received && !self.restricts(other))
    }

    /// The linked machines, or none while they can't be read.
    pub(crate) fn linked(&self) -> &[LinkedMachine] {
        self.machines.as_deref().unwrap_or_default()
    }

    fn restricts(&self, other: &SharedMachine) -> bool {
        self.restricted()
            .any(|machine| machine.identity.id == other.writer.machine)
    }

    fn others_where(&self, wanted: impl Fn(&SharedMachine) -> bool) -> Vec<String> {
        (self.setup.machines.iter())
            .filter(|other| other.writer.machine != self.this_machine.id && wanted(other))
            .map(|other| self.name(&other.writer.machine))
            .collect()
    }

    pub(crate) fn syncs(&self, id: &DaemonId) -> Syncs {
        let setup = &self.setup;
        if setup.machines.iter().any(|m| m.writer.machine == *id) {
            Syncs::Yes
        } else if setup.not_syncing.contains(id) {
            Syncs::No
        } else if setup.needs_update.contains(id) {
            Syncs::NeedsUpdate
        } else {
            Syncs::Unknown
        }
    }

    /// Whether the machine `id` told this one all it can: its settings, or
    /// that it doesn't sync.
    pub(super) fn told(&self, id: &DaemonId) -> bool {
        match self.syncs(id) {
            Syncs::Yes => {
                (self.setup.machines.iter()).any(|m| m.writer.machine == *id && m.received)
            }
            Syncs::No | Syncs::NeedsUpdate => true,
            Syncs::Unknown => false,
        }
    }

    /// The settings no machine shared yet, which this one could: not those
    /// a person here chose to keep for this machine.
    pub(crate) fn unshared(&self) -> Result<Vec<Setting>, Unreadable> {
        let mut settings = self.settings()?;
        settings.retain(|setting| {
            setting.standing == Standing::NotShared
                && setting.item.local.is_some()
                && setting.item.status == SharedStatus::Separate
        });
        Ok(settings)
    }

    /// What sharing `settings` as they are here lets agents do on the other
    /// machines: the setting, its value and that, to be said before the yes.
    pub(crate) fn sharing_allows(&self, settings: &[Setting]) -> Vec<(String, String, String)> {
        let said = settings.iter().filter_map(|setting| {
            let (item, local) = (&setting.item, setting.item.local.as_ref()?);
            let value = self.labels.value(&item.item, &local.value, &[]);
            Some((setting.label.clone(), value, setting.here_allows.clone()?))
        });
        said.collect()
    }

    /// The linked machines this one lets do less than a new link may. While
    /// both sync, each is sent every shared setting, and none it passes on
    /// is taken here.
    pub(crate) fn restricted(&self) -> impl Iterator<Item = &LinkedMachine> {
        (self.linked().iter()).filter(|machine| restricted_here(machine))
    }

    /// Whether settings that differ on `machine` become conflicts if it turns
    /// out to sync: not where neither takes the other's.
    pub(crate) fn may_conflict(&self, machine: &LinkedMachine) -> bool {
        self.syncs(&machine.identity.id) == Syncs::Unknown
            && !(restricted_here(machine) && restricted_there(machine))
    }

    /// The linked machines that don't sync yet, and could: their rho can, as
    /// far as known, and neither they nor this one restricts the other.
    pub(crate) fn could_join(&self) -> impl Iterator<Item = &LinkedMachine> {
        (self.linked().iter()).filter(|machine| {
            !restricted_here(machine)
                && !restricted_there(machine)
                && matches!(self.syncs(&machine.identity.id), Syncs::No | Syncs::Unknown)
        })
    }

    /// What this machine calls the machine `id`; its id when the two aren't
    /// linked.
    pub(super) fn name(&self, id: &DaemonId) -> String {
        if *id == self.this_machine.id {
            return self.this_machine.name.clone();
        }
        (self.linked().iter())
            .find(|machine| machine.identity.id == *id)
            .map_or_else(|| id.to_string(), |machine| machine.name.clone())
    }

    /// Every setting that can sync, in the order `/config` lists them.
    pub(crate) fn settings(&self) -> Result<Vec<Setting>, Unreadable> {
        let items = match &self.setup.settings {
            SharedSettings::Available { items } => items,
            SharedSettings::Unavailable { reason } => {
                return Err(match reason {
                    SharedUnavailable::Saving => Unreadable::StillSaving,
                    SharedUnavailable::Displaced { message }
                    | SharedUnavailable::Unreadable { message } => {
                        Unreadable::Broken(plain(message))
                    }
                    _ => Unreadable::newer(),
                })
            }
            _ => return Err(Unreadable::newer()),
        };
        let mut settings: Vec<_> = (items.iter())
            .map(|item| self.setting(item.clone()))
            .collect();
        settings.sort_by_key(|setting| self.labels.place(&setting.item.item));
        Ok(settings)
    }

    /// How many settings stand in each way that needs a person here.
    pub(crate) fn counts(&self) -> Result<Counts, Unreadable> {
        let mut counts = Counts::default();
        for setting in self.settings()? {
            match setting.standing {
                Standing::NotShared | Standing::Same => {}
                Standing::Undecided { .. } => counts.undecided += 1,
                Standing::Approval { .. } => counts.approvals += 1,
                Standing::Conflict { .. } => counts.conflicts += 1,
                Standing::Override { .. } => counts.overrides += 1,
                Standing::Waiting { .. } => counts.pending += 1,
            }
        }
        Ok(counts)
    }

    pub(super) fn setting(&self, item: SharedItem) -> Setting {
        Setting {
            label: self.labels.label(&item.item),
            standing: self.standing(&item),
            here_allows: item.local.as_ref().and_then(|local| {
                let shared = item.records.iter().map(|record| &record.value);
                self.labels.loosens(&local.value, shared)
            }),
            item,
        }
    }

    fn standing(&self, item: &SharedItem) -> Standing {
        let here = item.local.as_ref().map(|local| &local.value);
        let sides = self.sides(item);
        let shared = match sides.as_slice() {
            [] => return Standing::NotShared,
            [side] => side,
            [_, _, ..] => return self.conflict(item, sides),
        };
        let text = |value: &SharedValue, beside: &SharedValue| {
            self.labels.value(&item.item, value, &[beside])
        };
        let ours = here.map(|here| text(here, &shared.value));
        let theirs = match here {
            Some(here) => text(&shared.value, here),
            None => self.labels.value(&item.item, &shared.value, &[]),
        };
        let same = here.is_some_and(|here| self.labels.same(here, &shared.value));
        let allows = shared.allows.clone();
        let why = match (&item.status, ours) {
            (SharedStatus::Following, _) => return Standing::Same,
            // Also beside the shared value: it may say where to find
            // settings that were saved at the same moment.
            (SharedStatus::Invalid { message }, _) => Waiting::Refused(plain(message)),
            // It holds the shared value already, whatever keeps the daemon
            // from settling that; only an override is there to be removed.
            // What it allows, or an effect nobody can tell, is a question
            // all the same.
            (status, _)
                if same
                    && allows == Allows::Nothing
                    && (item.unanswered || *status != SharedStatus::Override) =>
            {
                return Standing::Same
            }
            // Two values that only do the same here: settling them may
            // change what another machine does.
            (SharedStatus::Conflict, _) if settled(item).is_none() => {
                return self.conflict(item, sides)
            }
            (SharedStatus::UpdateRequired | SharedStatus::Unknown, _) => Waiting::Update,
            (_, Some(here)) if item.unanswered => {
                return Standing::Undecided {
                    here,
                    shared: theirs,
                    allows,
                }
            }
            (SharedStatus::ApprovalRequired, Some(here)) => {
                return Standing::Approval {
                    here,
                    proposed: theirs,
                    from: shared.machines.join(", "),
                    allows,
                }
            }
            (SharedStatus::SignInRequired { provider }, _) => Waiting::SignIn {
                provider: plain(provider),
            },
            (
                SharedStatus::Override | SharedStatus::Conflict | SharedStatus::Separate,
                Some(here),
            ) => {
                return Standing::Override {
                    here,
                    shared: theirs,
                    allows,
                }
            }
            _ => Waiting::Update,
        };
        Standing::Waiting {
            here: here.map(|here| text(here, &shared.value)),
            shared: theirs,
            why,
            allows,
        }
    }

    fn conflict(&self, item: &SharedItem, sides: Vec<Side>) -> Standing {
        let values: Vec<_> = sides.iter().map(|side| &side.value).collect();
        let here =
            (item.local.as_ref()).map(|here| self.labels.value(&item.item, &here.value, &values));
        Standing::Conflict { here, sides }
    }

    /// The values the machines share `item` at, each once, with who chose
    /// it.
    fn sides(&self, item: &SharedItem) -> Vec<Side> {
        let mut sides: Vec<Side> = Vec::new();
        for record in &item.records {
            let name = self.name(&record.writer.machine);
            match (sides.iter_mut()).find(|side| self.labels.same(&side.value, &record.value)) {
                Some(side) if side.machines.contains(&name) => {}
                Some(side) => side.machines.push(name),
                None => sides.push(Side {
                    value: record.value.clone(),
                    text: String::new(),
                    machines: vec![name],
                    allows: self.allows(item, &record.value),
                    allows_elsewhere: None,
                }),
            }
        }
        // Beside this machine's value too, as picking a side may replace it.
        let here = item.local.iter().map(|local| local.value.clone());
        let values: Vec<_> = (sides.iter().map(|side| side.value.clone()))
            .chain(here)
            .collect();
        for side in &mut sides {
            let all: Vec<_> = values.iter().collect();
            side.text = self.labels.value(&item.item, &side.value, &all);
            side.allows_elsewhere = (self.labels.loosens(&side.value, &values))
                .filter(|text| !matches!(&side.allows, Allows::More(said) if said.contains(text)));
        }
        sides
    }

    /// What using `value` of `item` here would allow.
    fn allows(&self, item: &SharedItem, value: &SharedValue) -> Allows {
        let choice = item.choices.iter().find(|choice| choice.value == *value);
        let Some(effects) = choice.and_then(|choice| choice.allows.as_deref()) else {
            return Allows::Unusable;
        };
        if effects.is_empty() {
            return Allows::Nothing;
        }
        if !effects.iter().all(has_a_name) {
            return Allows::Unknown;
        }
        let says = |key| value.iter().any(|member| member.key() == key);
        let lines = effects.iter().filter(|effect| match effect {
            SharedEffect::Endpoint { key, .. } => !says(key),
            _ => true,
        });
        Allows::More(
            lines
                .filter_map(|effect| self.labels.effect_text(effect))
                .collect(),
        )
    }
}

impl Unreadable {
    fn newer() -> Self {
        Self::Broken("its rho is newer than this one".to_owned())
    }
}

/// Whether this rho can tell a person what `effect` is; the labels only
/// change how.
fn has_a_name(effect: &SharedEffect) -> bool {
    Labels::default().effect_text(effect).is_some()
}

/// The one value all records of `item` have; `None` when no machine shared
/// one, or while they differ.
fn settled(item: &SharedItem) -> Option<&SharedValue> {
    let (first, rest) = item.records.split_first()?;
    (rest.iter().all(|record| record.value == first.value)).then_some(&first.value)
}

impl Setting {
    /// See [`settled`].
    pub(super) fn settled_value(&self) -> Option<&SharedValue> {
        settled(&self.item)
    }

    /// Whether the shared value can be used here without asking: it does
    /// what this machine's own does, and is known to allow nothing.
    pub(super) fn needs_no_answer(&self) -> bool {
        self.standing == Standing::Same
            && self.item.unanswered
            && (self.settled_value())
                .and_then(|value| self.effects(value))
                .is_some_and(<[_]>::is_empty)
    }

    /// Whether a person here can agree to use the shared value.
    pub(crate) fn can_use_shared(&self) -> bool {
        (self.settled_value()).is_some_and(|value| self.effects(value).is_some())
    }

    /// What using `value` here would allow, as the daemon says it; `None`
    /// when a person can't be told.
    pub(super) fn effects(&self, value: &SharedValue) -> Option<&[SharedEffect]> {
        let choice = (self.item.choices.iter()).find(|choice| choice.value == *value)?;
        let effects = choice.allows.as_deref()?;
        effects.iter().all(has_a_name).then_some(effects)
    }

    /// Whether another machine may ask a person there before it uses a new
    /// value: a looser mode, another classifier or another address.
    pub(crate) fn may_need_approval(&self) -> bool {
        let key = self.item.item.as_str();
        key == MODE
            || key == CONVERSATION_MODEL
            || (key.starts_with("web_search.") && key.ends_with("_url"))
    }

    /// Whether a person here has something to decide or to know about it.
    pub(crate) fn needs_review(&self) -> bool {
        match self.standing {
            Standing::NotShared | Standing::Same => false,
            Standing::Undecided { .. }
            | Standing::Override { .. }
            | Standing::Conflict { .. }
            | Standing::Approval { .. }
            | Standing::Waiting { .. } => true,
        }
    }

    /// Whether it waits for a person here, or for this machine to be able to
    /// use it. An override doesn't: a person chose it.
    pub(crate) fn waits(&self) -> bool {
        match self.standing {
            Standing::Undecided { .. }
            | Standing::Approval { .. }
            | Standing::Conflict { .. }
            | Standing::Waiting { .. } => true,
            Standing::NotShared | Standing::Same | Standing::Override { .. } => false,
        }
    }

    /// Whether the two are one setting, read at different times.
    pub(crate) fn is(&self, other: &Self) -> bool {
        self.item.item == other.item.item
    }
}
