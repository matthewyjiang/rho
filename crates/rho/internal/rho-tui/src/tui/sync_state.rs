//! What this machine syncs with the machines it is linked with
//! (`app::machines_sync`), as the terminal keeps it current: read with the
//! daemon's settings, and again whenever the daemon says that it changed.
//!
//! A change from another machine that needs a person's approval here is told
//! in the conversation, once, and reviewed where the person opens it
//! (`/machines`, `/config`): it never opens over what they are typing.

use super::{
    daemon_requests::{Settle, SyncChange},
    daemon_settings::DaemonSettings,
    settings_screen::status_label,
    App, Entry, InlineChoice, InlineChoicePending, PickerBadge, PickerBadgeTone, UiPicker,
};
use crate::tui::inline_choice::InlineChoiceOption;
use rho_daemon_link::machines_client::labels::whose_value;
use rho_daemon_link::machines_sync::{
    mode_allows, Allows, Decision, Setting, Standing, Unreadable, View,
};

/// What the daemon connection says of what syncs.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SyncUpdate {
    /// It changed, so it is to be read again.
    Changed,
    Read(Result<Box<View>, String>),
    /// Turning it on, or sharing the rest, is over: how it stands now, and
    /// why it stopped if it did.
    SetUp {
        view: Option<Box<View>>,
        failure: Option<String>,
    },
}

/// What the terminal knows of what this machine syncs.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SyncReading {
    /// The daemon is too old to sync.
    Unsupported,
    /// It could not be read yet, for this reason.
    Failed(String),
    Read(Box<View>),
}

/// Why `/config` can't show how the settings sync.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SyncTrouble {
    /// It can't be told whether this machine syncs. Most don't, and their
    /// settings stay theirs to change, so a change is saved here alone.
    SavesHere(String),
    /// It syncs. Saved here alone, a change would become an override nobody
    /// chose, so there is none.
    Refuses(Unreadable),
}

impl SyncTrouble {
    pub(super) fn text(&self) -> String {
        match self {
            Self::SavesHere(why) => {
                format!("Saves on this machine only: could not read what syncs: {why}")
            }
            Self::Refuses(why) => format!("could not read what syncs: {why}"),
        }
    }

    /// Whether it is over in a moment, so that a page doesn't mention it.
    fn passes(&self) -> bool {
        match self {
            Self::SavesHere(_) => false,
            Self::Refuses(why) => *why == Unreadable::StillSaving,
        }
    }
}

/// Whether what syncs is being read, so that a burst of changes is not read
/// once each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SyncRead {
    #[default]
    Settled,
    Reading,
    /// It changed since the read began, so another follows.
    ReadingOld,
}

impl App {
    /// What this machine syncs; `None` while it doesn't.
    pub(super) fn syncing(&self) -> Option<&View> {
        (self.daemon_settings.as_ref()?.sync()).filter(|view| view.is_syncing())
    }

    /// Why `/config` can't show how the settings sync, when it can't, and
    /// what that means for a change made there.
    pub(super) fn sync_trouble(&self) -> Option<SyncTrouble> {
        match self.daemon_settings.as_ref()?.sync_reading() {
            SyncReading::Unsupported => None,
            SyncReading::Failed(why) => Some(SyncTrouble::SavesHere(why.clone())),
            SyncReading::Read(view) if !view.is_syncing() => None,
            SyncReading::Read(view) => view.settings().err().map(SyncTrouble::Refuses),
        }
    }

    /// [`Self::sync_trouble`], when a page is to say so.
    pub(super) fn lasting_sync_trouble(&self) -> Option<SyncTrouble> {
        self.sync_trouble().filter(|trouble| !trouble.passes())
    }

    pub(super) fn show_sync_update(&mut self, update: SyncUpdate) {
        match update {
            SyncUpdate::Changed => self.read_sync(),
            SyncUpdate::SetUp { view, failure } => self.show_set_up(view, failure),
            SyncUpdate::Read(read) => {
                let again = std::mem::take(&mut self.sync_read) == SyncRead::ReadingOld;
                let known = (self.daemon_settings.as_ref()).and_then(DaemonSettings::sync);
                match read {
                    // Rebuilding the page would forget the first press of a
                    // double click.
                    Ok(view) if known == Some(&*view) => {}
                    Ok(view) => {
                        self.take_sync_reading(SyncReading::Read(view));
                        self.refresh_open_config_page();
                    }
                    // The last reading stays: the daemon refuses an answer
                    // about an old one.
                    Err(why) => {
                        if let Some(settings) = &mut self.daemon_settings {
                            if settings.sync().is_none() {
                                settings.set_sync(SyncReading::Failed(why));
                            }
                        }
                    }
                }
                if again {
                    self.read_sync();
                }
            }
        }
    }

    pub(super) fn take_sync_reading(&mut self, reading: SyncReading) {
        if let Some(settings) = &mut self.daemon_settings {
            settings.set_sync(reading);
            self.tell_new_approvals();
        }
    }

    /// Reads what syncs, once the read under way is done.
    pub(super) fn read_sync(&mut self) {
        // Read with the settings, on a daemon that can sync.
        match self
            .daemon_settings
            .as_ref()
            .map(|settings| settings.sync_reading())
        {
            None | Some(SyncReading::Unsupported) => return,
            Some(SyncReading::Failed(_) | SyncReading::Read(_)) => {}
        }
        match self.sync_read {
            SyncRead::Settled => {
                if self.info.session.daemon.request_sync().is_ok() {
                    self.sync_read = SyncRead::Reading;
                }
            }
            SyncRead::Reading | SyncRead::ReadingOld => self.sync_read = SyncRead::ReadingOld,
        }
    }

    /// Says which changes wait for an approval here, each once.
    pub(super) fn tell_new_approvals(&mut self) {
        let Some(view) = self.syncing() else {
            return;
        };
        // While they can't be read, what was told stays told.
        let Ok(waiting) = approvals(view) else {
            return;
        };
        let this = view.this_machine.name.clone();
        let told = std::mem::replace(&mut self.told_approvals, waiting.clone());
        for setting in waiting {
            let Standing::Approval { from, proposed, .. } = &setting.standing else {
                continue;
            };
            // The same change may come again by another way.
            if (told.iter()).any(|told| told.is(&setting) && told.standing == setting.standing) {
                continue;
            }
            self.insert_entry(&Entry::Alert(format!(
                "approval required on {this}: {} {proposed}, set on {from}; review it in /machines",
                status_label(&setting.label)
            )));
        }
    }

    /// Carries out `decision` about `setting`; the status says `done` once it
    /// is, or `elsewhere` when this machine keeps an override.
    pub(super) fn settle(
        &mut self,
        setting: Setting,
        decision: Decision,
        done: String,
        elsewhere: Option<String>,
    ) {
        let Some(view) = self.syncing().cloned() else {
            return;
        };
        self.send_settles(vec![Settle {
            view,
            label: status_label(&setting.label),
            setting,
            decision,
            done,
            elsewhere,
        }]);
    }

    /// Carries `settles` out in turn, up to the first that fails.
    pub(super) fn send_settles(&mut self, settles: Vec<Settle>) {
        // Keeping a value, or trying one again that waits, may show nothing on
        // the row, and the next change there would pass for the person's own.
        let shows = settles.iter().any(|settle| match settle.decision {
            Decision::KeepMine => false,
            Decision::UseShared => !matches!(settle.setting.standing, Standing::Waiting { .. }),
            Decision::ShareMine
            | Decision::Pick(_)
            | Decision::ForAll(_)
            | Decision::ForAllWithKept(_)
            | Decision::OnlyHere(_) => true,
        });
        if let Err(error) = self
            .info
            .session
            .daemon
            .change_sync(SyncChange::Settle(settles))
        {
            self.insert_entry(&Entry::Error(format!(
                "could not change the settings: {error}"
            )));
        } else if shows {
            self.expect_own_change();
        }
    }

    /// The answer to [`share_kept_choice`], about the changes it held back.
    pub(super) fn submit_share_kept(
        &mut self,
        value: &str,
        settles: Vec<Settle>,
        parent: Option<Box<UiPicker>>,
    ) {
        self.restore_choice_parent_picker(parent);
        if value == SHARE {
            self.send_settles(settles);
        }
    }

    /// Asks what to do with `setting`, which waits for an answer here, over
    /// the open page.
    pub(super) fn open_sync_answer(&mut self, setting: Setting) -> anyhow::Result<()> {
        let Some(view) = self.syncing() else {
            return Ok(());
        };
        let this = &view.this_machine.name;
        let Some((title, text)) = question(&setting, this) else {
            // It is settled meanwhile.
            self.refresh_open_config_page();
            return Ok(());
        };
        let options = answers(&setting, this)
            .into_iter()
            .map(|answer| answer.option);
        let choice = InlineChoice::new(title, text, options.collect())?;
        let pending = InlineChoicePending::SyncAnswer(Box::new(setting));
        self.open_choice_over_picker(choice, pending, "choose a value")
    }

    /// Carries out what a person chose on [`Self::open_sync_answer`]'s page.
    pub(super) fn submit_sync_answer(
        &mut self,
        value: &str,
        setting: Setting,
        parent: Option<Box<UiPicker>>,
    ) {
        self.restore_choice_parent_picker(parent);
        let Some(view) = self.syncing() else {
            return;
        };
        let answer = (answers(&setting, &view.this_machine.name).into_iter())
            .find(|answer| answer.option.value == value);
        if let Some(answer) = answer {
            self.settle(setting, answer.decision, answer.done, answer.elsewhere);
        }
    }
}

/// The choice's value that shares what this machine keeps for itself.
const SHARE: &str = "share";

/// Asks before `settles`, changes for all machines, share values this machine
/// keeps for itself; `None` when they share none. The choice that changes
/// nothing comes first.
pub(super) fn share_kept_choice(settles: &[Settle]) -> Option<anyhow::Result<InlineChoice>> {
    let (asked, change) = settles.iter().find_map(|settle| match &settle.decision {
        Decision::ForAllWithKept(change) => Some((settle, change)),
        _ => None,
    })?;
    let view = &asked.view;
    let this = &view.this_machine.name;
    let kept = view.beside(&asked.setting, change);
    let mut lines = Vec::new();
    if let Some(value) = view.value_in(std::slice::from_ref(change), change.key()) {
        lines.extend(mode_allows(change.key(), &value).map(String::from));
    }
    if kept.is_empty() {
        lines.push(format!("{this} keeps this setting for itself."));
    } else {
        lines.push(format!(
            "It is shared only together with these, which {this} keeps for itself:"
        ));
        lines.extend((kept.iter()).map(|(label, value)| format!("  {label}: {value}")));
    }
    // One led by its mode shares the mode chosen, which is above.
    if !asked.setting.is_led_by(change.key()) {
        lines.extend(sharing_allows(view, std::slice::from_ref(&asked.setting)));
    }
    for other in settles {
        if let Decision::ForAll(also) | Decision::ForAllWithKept(also) = &other.decision {
            if also != change {
                let text = other.view.change_text(&other.setting, also);
                lines.push(format!("Also changes {}: {text}", other.label));
            }
        }
    }
    let (keep, share, own) = match kept.is_empty() {
        true => ("Keep it", "Share it", "value"),
        false => ("Keep them", "Share them all", "values"),
    };
    Some(InlineChoice::new(
        format!(
            "Share {}: {} with all machines?",
            asked.label,
            view.change_text(&asked.setting, change)
        ),
        lines.join("\n"),
        vec![
            InlineChoiceOption::available(
                "keep",
                'k',
                format!("{keep} on {this} only"),
                "Changes nothing",
            ),
            InlineChoiceOption::available(
                SHARE,
                's',
                share,
                format!("{this} goes on using its own {own}, as an override"),
            ),
        ],
    ))
}

/// One thing a person can do with a setting that waits for them.
struct Answer {
    option: InlineChoiceOption,
    decision: Decision,
    /// The status once it is done, and the one for when only the other
    /// machines take it: see [`Settle`].
    done: String,
    elsewhere: Option<String>,
}

/// The title and the text above [`answers`]; `None` when `setting` waits for
/// nobody here.
fn question(setting: &Setting, this: &str) -> Option<(String, String)> {
    let label = &setting.label;
    Some(match &setting.standing {
        Standing::Approval {
            here,
            proposed,
            from,
            ..
        } => (
            format!("Allow {proposed} on {this}?"),
            format!("{label}, {here} → {proposed}. Change from {from}."),
        ),
        Standing::Undecided { here, shared, .. } => {
            (label.clone(), format!("{this}: {here} · shared: {shared}"))
        }
        Standing::Waiting {
            here: Some(here),
            shared,
            why,
            ..
        } => (
            label.clone(),
            format!(
                "{this}: {here} · shared: {shared}\nPending: {}",
                why.text(this)
            ),
        ),
        Standing::Conflict { here, .. } => (
            format!("Conflict: {label}"),
            here.as_ref()
                .map(|here| format!("{this} now: {here}"))
                .unwrap_or_default(),
        ),
        Standing::NotShared
        | Standing::Same
        | Standing::Override { .. }
        | Standing::Waiting { here: None, .. } => return None,
    })
}

/// What a person can do with `setting`. What changes nothing here comes
/// first, for a careless Enter.
fn answers(setting: &Setting, this: &str) -> Vec<Answer> {
    let label = status_label(&setting.label);
    let keep = |here: &str, detail: &str, still: &str| Answer {
        option: InlineChoiceOption::available(
            "keep",
            'k',
            format!("Keep {here} on {this}"),
            detail,
        ),
        decision: Decision::KeepMine,
        done: format!("{label}: kept {here} on {this}, as an override{still}"),
        elsewhere: None,
    };
    let keep_override = |here: &str| {
        let detail = "As an override: later changes for all machines don't apply here";
        keep(here, detail, "")
    };
    let for_all = |option, decision, value: &str| Answer {
        option,
        decision,
        done: shared_status(setting, &label, value, "all machines"),
        elsewhere: Some(shared_status(setting, &label, value, "the other machines")),
    };
    let when = if setting.may_need_approval() {
        "Other machines may ask for approval first"
    } else {
        "Changes them now"
    };
    match &setting.standing {
        Standing::Approval {
            here,
            proposed,
            allows,
            ..
        } => vec![
            keep_override(here),
            Answer {
                option: use_option(format!("Use {proposed} on {this}"), None, allows),
                decision: Decision::UseShared,
                done: format!("allowed {proposed} on {this}"),
                elsewhere: None,
            },
        ],
        Standing::Undecided {
            here,
            shared,
            allows,
        }
        | Standing::Waiting {
            here: Some(here),
            shared,
            allows,
            ..
        } => vec![
            keep_override(here),
            Answer {
                option: use_option(
                    format!("Use {shared} on {this}"),
                    Some("As on all machines"),
                    allows,
                ),
                decision: Decision::UseShared,
                done: format!("{label} on {this}: {shared}, as on all machines"),
                elsewhere: None,
            },
            for_all(
                InlineChoiceOption::available(
                    "share",
                    'a',
                    format!("Use {here} on all machines"),
                    std::iter::once(when)
                        .chain(setting.here_allows.as_deref())
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
                Decision::ShareMine,
                here,
            ),
        ],
        Standing::Conflict { here, sides } => {
            let kept = here.as_ref().map(|here| {
                keep(
                    here,
                    "As an override. The conflict stays open until a value is chosen for all machines",
                    "; the conflict stays open",
                )
            });
            let mut sides: Vec<_> = sides.iter().collect();
            sides.sort_by_key(|side| !side.machines.iter().any(|machine| machine == this));
            let shortcuts = ('1'..='9').chain(('a'..='z').filter(|key| *key != 'k'));
            let picks = (sides.into_iter().zip(shortcuts)).map(|(side, shortcut)| {
                // One this machine can't use may still be right for the
                // others, and is asked about here after.
                let detail: Vec<_> = std::iter::once(whose_value(&side.machines))
                    .chain(allowed(&side.allows))
                    .chain(side.allows_elsewhere.clone())
                    .collect();
                for_all(
                    InlineChoiceOption::available(
                        shortcut,
                        shortcut,
                        format!("Use {} on all machines", side.text),
                        detail.join(" · "),
                    ),
                    Decision::Pick(side.clone()),
                    &side.text,
                )
            });
            kept.into_iter().chain(picks).collect()
        }
        Standing::NotShared
        | Standing::Same
        | Standing::Override { .. }
        | Standing::Waiting { here: None, .. } => Vec::new(),
    }
}

/// What sharing `settings`, which no machine shared yet, lets agents do on
/// the other machines: a sentence or two for each that allows something.
pub(super) fn sharing_allows(view: &View, settings: &[Setting]) -> Vec<String> {
    (view.sharing_allows(settings).into_iter())
        .map(|(label, value, allows)| format!("{label} is shared too: {value}. {allows}"))
        .collect()
}

/// The status once `value` of `label`, in `setting`, went to `machines`: one
/// that has to ask a person first may not use it yet.
pub(super) fn shared_status(setting: &Setting, label: &str, value: &str, machines: &str) -> String {
    if setting.may_need_approval() {
        format!(
            "{label}: {value} is the shared value now; other machines may ask for approval first"
        )
    } else {
        format!("{label}: shared {value} with {machines}")
    }
}

/// The choice to use a shared value here, with what it lets agents do; not
/// to be chosen when a person can't agree to it.
fn use_option(label: String, detail: Option<&str>, allows: &Allows) -> InlineChoiceOption {
    let detail: Vec<_> = (detail.map(str::to_owned).into_iter())
        .chain(allowed(allows))
        .collect();
    let detail = detail.join(" · ");
    match allows {
        Allows::Nothing | Allows::More(_) => {
            InlineChoiceOption::available("use", 'u', label, detail)
        }
        Allows::Unknown | Allows::Unusable => {
            InlineChoiceOption::unavailable("use", 'u', label, detail)
        }
    }
}

/// What a value lets agents do here beyond what it says itself, one text for
/// each.
pub(super) fn allowed(allows: &Allows) -> Vec<String> {
    match allows {
        Allows::Nothing => Vec::new(),
        Allows::More(texts) => texts.clone(),
        Allows::Unknown => vec!["Rho update required to tell what it allows".into()],
        Allows::Unusable => vec!["This machine can't use it as it is set up".into()],
    }
}

/// What makes a setting stand apart, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Attention {
    Approval,
    Conflict,
    /// It differs since this machine began to sync, and nobody chose yet.
    Undecided,
    Pending,
    Override,
}

impl Attention {
    pub(super) fn of(standing: &Standing) -> Option<Self> {
        match standing {
            Standing::NotShared | Standing::Same => None,
            Standing::Approval { .. } => Some(Self::Approval),
            Standing::Conflict { .. } => Some(Self::Conflict),
            Standing::Undecided { .. } => Some(Self::Undecided),
            Standing::Waiting { .. } => Some(Self::Pending),
            Standing::Override { .. } => Some(Self::Override),
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval required",
            Self::Conflict => "Conflict",
            Self::Undecided => "To choose",
            Self::Pending => "Pending",
            Self::Override => "Override",
        }
    }

    pub(super) fn badge(self) -> PickerBadge {
        PickerBadge {
            text: self.label().into(),
            tone: match self {
                Self::Approval | Self::Conflict | Self::Undecided | Self::Pending => {
                    PickerBadgeTone::Warning
                }
                // A person chose it.
                Self::Override => PickerBadgeTone::Muted,
            },
        }
    }
}

/// The changes that wait for a person's approval on this machine.
pub(super) fn approvals(view: &View) -> Result<Vec<Setting>, Unreadable> {
    let mut settings = view.settings()?;
    settings.retain(|setting| matches!(setting.standing, Standing::Approval { .. }));
    Ok(settings)
}
