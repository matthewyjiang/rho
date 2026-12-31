//! Linking a machine from `/machines`: over ssh, with a link code from the
//! other machine, or with one shown here.
//!
//! One link is made at a time. It goes on when its page closes, and then
//! ends in the conversation, never in a question over what someone types.

use rho_protocol::{LinkGrant, LinkedMachine, PermissionMode};

use super::{
    background_tasks::TaskId,
    inline_choice::InlineChoiceOption,
    machines::{shown, MachinesChoice, MachinesOutput, MachinesTask},
    machines_failures::{expired_code, failure_page, offered},
    settings_screen::ConfigPage,
    App, ComposerMode, Entry, InlineChoice, InlineChoicePending,
};
use rho_daemon_link::machines_client::{
    host_key::OfferedKey,
    join::{OtherMachine, OtherResult, Others},
    labels::{and_list, Clock},
    ssh_hosts::is_host,
    steps::{self, LinkCode, LinkFailure},
};

/// What a person gave to link with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LinkTarget {
    /// A host for ssh.
    Host(String),
    /// A link code, and the name of the machine that made it.
    Code { string: String, from: String },
}

/// Which of the machines here a new one is linked with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    /// This machine, and every one it is linked with.
    All,
    OnlyThis,
}

/// The link being made, or the last one tried.
#[derive(Debug)]
pub(super) struct Linking {
    pub(super) target: LinkTarget,
    reach: Reach,
    pub(super) stage: Stage,
    /// Whether the person saw how it ended.
    seen: bool,
}

#[derive(Debug)]
pub(super) enum Stage {
    /// Linking it with this machine.
    Linking,
    Failed(LinkFailure),
    /// Linked with this machine.
    Joined {
        machine: Box<LinkedMachine>,
        others: OthersStage,
    },
}

/// How linking with this machine's other machines stands.
#[derive(Debug)]
pub(super) enum OthersStage {
    NotWanted,
    Linking,
    Done(Vec<OtherMachine>),
    /// They could not be asked, for a reason to show.
    Failed(String),
}

/// The link code to run on another machine.
#[derive(Debug)]
pub(super) enum LinkCodeState {
    Requested(Reach),
    Works(LinkCode, Reach),
}

/// The choices of which machines to link with.
const ALL: &str = "all";
const ONLY_THIS: &str = "only_this";
/// The answer that trusts a host key.
pub(super) const TRUST: &str = "trust";

impl LinkTarget {
    /// What the line `text` names; why it is nothing to link with.
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if steps::is_pairing_string(text) {
            return match steps::link_string_from(text) {
                Ok(from) => Ok(Self::Code {
                    string: text.to_owned(),
                    from: shown(&from),
                }),
                Err(failure) => Err(failure_page("", &failure).title),
            };
        }
        if !is_host(text) {
            return Err("enter an SSH host or a link code".into());
        }
        Ok(Self::Host(text.to_owned()))
    }

    pub(super) fn name(&self) -> String {
        match self {
            Self::Host(host) => shown(host),
            Self::Code { from, .. } => from.clone(),
        }
    }
}

impl Linking {
    pub(super) fn name(&self) -> String {
        match &self.stage {
            Stage::Joined { machine, .. } => shown(&machine.name),
            Stage::Linking | Stage::Failed(_) => self.target.name(),
        }
    }

    pub(super) fn runs(&self) -> bool {
        matches!(
            self.stage,
            Stage::Linking
                | Stage::Joined {
                    others: OthersStage::Linking,
                    ..
                }
        )
    }

    /// Whether `/machines` still leads to it: it runs, or ended unseen.
    pub(super) fn is_open(&self) -> bool {
        self.runs() || !self.seen
    }
}

/// Whether `grant` is what a new link gives.
pub(super) fn is_full(grant: &LinkGrant) -> bool {
    grant.sessions && grant.max_permission_mode == PermissionMode::Bypass && grant.folders.is_none()
}

/// Whether `machine` links others on this one's word, as one that restricts
/// this one doesn't.
pub(super) fn links_others(machine: &LinkedMachine) -> bool {
    machine.may_there.as_ref().is_none_or(is_full)
}

impl App {
    /// Asks which machines to link `target` with, unless a link is being
    /// made.
    pub(super) fn ask_link_access(&mut self, target: LinkTarget) -> anyhow::Result<()> {
        if let Some(running) = self.machines.linking.as_ref().filter(|link| link.runs()) {
            self.set_status(format!("still linking {}", running.name()));
            return Ok(());
        }
        let this = self.this_machine_name();
        let (others, left_out): (Vec<_>, Vec<_>) = (self.machines.listed.iter())
            .flat_map(|listed| &listed.machines)
            .partition(|machine| links_others(machine));
        let mut access = "Agents get full access in both directions: they may start sessions up to bypass, in any folder. You can change this later in /machines.".to_owned();
        let mut options = Vec::new();
        // Only over ssh can it be told to link with the others.
        if matches!(target, LinkTarget::Host(_)) && !others.is_empty() {
            let others = others.iter().map(|machine| shown(&machine.name));
            let names = and_list(std::iter::once(this.clone()).chain(others));
            if !left_out.is_empty() {
                access.push_str(&format!(
                    "\nMachines that restrict {this} are left out: {}.",
                    and_list(left_out.iter().map(|machine| shown(&machine.name)))
                ));
            }
            options.push(InlineChoiceOption::available(
                ALL,
                'a',
                format!("Link to {names}"),
                "",
            ));
        }
        options.push(InlineChoiceOption::available(
            ONLY_THIS,
            'w',
            if options.is_empty() {
                format!("Link to {this}")
            } else {
                format!("Link to {this} only")
            },
            "",
        ));
        let choice = InlineChoice::new(format!("Link {}", target.name()), access, options)?;
        self.open_machines_choice(choice, MachinesChoice::LinkAccess { target });
        Ok(())
    }

    /// Links `target`, as the choice `value` of [`Self::ask_link_access`]
    /// says, and shows its page.
    pub(super) fn start_link(&mut self, target: LinkTarget, value: &str) {
        self.machines.linking = Some(Linking {
            target,
            reach: if value == ALL {
                Reach::All
            } else {
                Reach::OnlyThis
            },
            stage: Stage::Linking,
            seen: false,
        });
        self.run_link(/*trust*/ None);
        self.open_config_page(ConfigPage::Linking);
        self.say_linking();
    }

    /// Tries the link that failed again, once the ssh host key `trust` is
    /// saved.
    pub(super) fn retry_link(&mut self, trust: Option<Box<OfferedKey>>) {
        let Some(linking) = &mut self.machines.linking else {
            return;
        };
        linking.stage = Stage::Linking;
        linking.seen = false;
        self.run_link(trust);
        self.refresh_open_config_page();
        self.say_linking();
    }

    fn say_linking(&mut self) {
        if let Some(linking) = &self.machines.linking {
            self.set_status(format!("linking {}", linking.name()));
        }
    }

    fn run_link(&mut self, trust: Option<Box<OfferedKey>>) {
        let Some(target) = self
            .machines
            .linking
            .as_ref()
            .map(|link| link.target.clone())
        else {
            return;
        };
        let started = self.spawn_machines(
            MachinesTask::Link,
            async move |link| {
                let (client, mut notes) = (link.client(), Vec::new());
                let result = match &target {
                    LinkTarget::Host(host) => {
                        steps::link_host(client, host, trust, &mut notes).await
                    }
                    LinkTarget::Code { string, .. } => {
                        steps::link_code(client, string, &mut notes).await
                    }
                };
                Ok((notes, result))
            },
            |done| {
                let (notes, result) = done.unwrap_or_else(|lost| (Vec::new(), Err(lost)));
                MachinesOutput::Linked { notes, result }
            },
        );
        if !started {
            self.machines.linking = None;
        }
        self.wait_for_code();
    }

    pub(super) fn finish_link(&mut self, result: Result<LinkedMachine, LinkFailure>) {
        let this = self.this_machine_name();
        let Some(linking) = &mut self.machines.linking else {
            return;
        };
        match result {
            Ok(machine) => {
                let name = shown(&machine.name);
                if let Some(LinkCodeState::Works(code, _)) = &mut self.machines.code {
                    code.linked_otherwise(&machine);
                }
                linking.stage = Stage::Joined {
                    machine: Box::new(machine),
                    others: OthersStage::NotWanted,
                };
                match linking.reach {
                    Reach::All => self.link_with_others(),
                    Reach::OnlyThis => {
                        self.end_link(format!("linked {this} and {name}"), /*all*/ true);
                    }
                }
                self.read_machines();
            }
            Err(failure) => {
                let name = linking.name();
                let why = failure_page(&name, &failure).title;
                linking.stage = Stage::Failed(failure);
                if self.on_linking_page() {
                    // Not seen yet: a key pressed just now may close the page.
                    self.set_status(format!("could not link {name}"));
                } else {
                    self.insert_entry(&Entry::Error(format!(
                        "could not link {name}: {why}; review it in /machines"
                    )));
                }
            }
        }
        self.wait_for_code();
    }

    /// Has the machine just linked over ssh link with this one's others.
    pub(super) fn link_with_others(&mut self) {
        let Some(this) = (self.machines.listed.as_ref()).map(|l| l.this_machine.id.clone()) else {
            return;
        };
        let Some(Linking {
            target: LinkTarget::Host(host),
            stage: Stage::Joined { others, .. },
            seen,
            ..
        }) = &mut self.machines.linking
        else {
            return;
        };
        *others = OthersStage::Linking;
        *seen = false;
        let host = host.clone();
        let started = self.spawn_machines(
            MachinesTask::LinkOthers,
            async move |_| steps::link_others(&host, &this).await,
            MachinesOutput::LinkedOthers,
        );
        if !started {
            self.machines.linking = None;
        }
        self.refresh_open_config_page();
    }

    pub(super) fn finish_link_others(&mut self, result: Result<Others, LinkFailure>) {
        let this = self.this_machine_name();
        let Some(Linking {
            target,
            stage: Stage::Joined { machine, others },
            ..
        }) = &mut self.machines.linking
        else {
            return;
        };
        let name = shown(&machine.name);
        *others = match result {
            Ok(Others::Asked { others }) => OthersStage::Done(others),
            Ok(Others::NotAsked { error }) => OthersStage::Failed(shown(&error)),
            // Linking the two worked, so rho there only lacks this command.
            Err(LinkFailure::TooOld(_)) => {
                OthersStage::Failed(format!("Rho update required on {}", target.name()))
            }
            Err(failure) => {
                let page = failure_page(&target.name(), &failure);
                OthersStage::Failed(page.title)
            }
        };
        let left = match others {
            OthersStage::Done(others) => and_list(
                (others.iter())
                    .filter(|other| matches!(other.result, OtherResult::NotLinked { .. }))
                    .map(|other| shown(&other.machine.name)),
            ),
            OthersStage::Failed(_) => "your other machines".to_owned(),
            OthersStage::NotWanted | OthersStage::Linking => String::new(),
        };
        let mut said = format!("linked {this} and {name}");
        if !left.is_empty() {
            said.push_str(&format!("; {name} is not linked to {left}"));
        }
        self.end_link(said, /*all*/ left.is_empty());
    }

    /// Says how the link ended: on its page, or else in the conversation,
    /// after which nothing is left to see when it linked `all` it should.
    fn end_link(&mut self, said: String, all: bool) {
        if self.on_linking_page() {
            self.set_status(said);
            self.see_link_result();
        } else {
            self.insert_entry(&Entry::Notice(said));
            if let Some(linking) = &mut self.machines.linking {
                linking.seen = all;
            }
        }
    }

    fn on_linking_page(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker) if picker.config_page() == Some(ConfigPage::Linking)
        )
    }

    /// Notes that the person sees how the link ended. What to do about a
    /// failure waits for `Enter` on its row: a page that opened by itself
    /// would take a key meant for this one.
    pub(super) fn see_link_result(&mut self) {
        let Some(linking) = &mut self.machines.linking else {
            return;
        };
        if linking.runs() {
            return;
        }
        linking.seen = true;
    }

    /// Opens why the link failed, with what fixes it.
    pub(super) fn review_link_failure(&mut self) {
        let Some(Linking {
            target,
            reach,
            stage: Stage::Failed(failure),
            seen,
            ..
        }) = &mut self.machines.linking
        else {
            return;
        };
        *seen = true;
        let name = target.name();
        let Some(key) = offered(failure) else {
            let (choice, answers) = failure_page(&name, failure).choice(*reach);
            self.open_machines_choice(choice, answers);
            return;
        };
        // Neither one `Enter` too many nor typed or pasted text trusts it.
        let choice = InlineChoice::new(
            format!("Trust {name}?"),
            format!(
                "Compare this host key with the one on {name}:\n{}",
                key.fingerprint()
            ),
            vec![
                InlineChoiceOption::without_shortcut("no", "Don't trust"),
                InlineChoiceOption::without_shortcut(TRUST, "Trust"),
            ],
        );
        let answers = MachinesChoice::Trust {
            key: Box::new(key.clone()),
        };
        if let Ok(choice) = choice {
            self.open_machines_choice(choice, answers);
        }
    }

    /// Shows a link code for a machine to link with `reach`: the one that
    /// still works, or else a new one.
    pub(super) fn request_link_code(&mut self, reach: Reach) {
        match &mut self.machines.code {
            Some(LinkCodeState::Works(code, for_reach))
                if Clock::local().now < code.minted.expires_at =>
            {
                *for_reach = reach;
                let code = code.clone();
                self.open_link_code(&code, reach);
            }
            Some(LinkCodeState::Requested(for_reach)) => *for_reach = reach,
            Some(LinkCodeState::Works(..)) | None => {
                // The wait for the code before says nothing of this one.
                self.stop_waiting_for_code();
                let started = self.spawn_machines(
                    MachinesTask::OfferCode,
                    async move |link| {
                        let mut notes = Vec::new();
                        let result = (steps::offer_code(link.client(), &mut notes).await)
                            .map_err(|error| error.to_string());
                        Ok::<_, String>((notes, result))
                    },
                    |done| {
                        let (notes, result) = done.unwrap_or_else(|lost| (Vec::new(), Err(lost)));
                        MachinesOutput::Code { notes, result }
                    },
                );
                self.machines.code = started.then_some(LinkCodeState::Requested(reach));
                if started {
                    self.set_status("getting a link code");
                }
            }
        }
    }

    pub(super) fn show_link_code(&mut self, result: Result<LinkCode, String>) {
        let Some(LinkCodeState::Requested(reach)) = self.machines.code.take() else {
            return;
        };
        match result {
            Ok(mut code) => {
                // Linked while the code was made, so perhaps not listed
                // before it.
                if let Some(Stage::Joined { machine, .. }) =
                    self.machines.linking.as_ref().map(|linking| &linking.stage)
                {
                    code.linked_otherwise(machine);
                }
                self.machines.code = Some(LinkCodeState::Works(code.clone(), reach));
                self.wait_for_code();
                // Closed meanwhile, it waits for the next `Show link code…`.
                if self.on_machines_picker() {
                    self.open_link_code(&code, reach);
                }
            }
            Err(error) => self.insert_entry(&Entry::Error(error)),
        }
    }

    fn stop_waiting_for_code(&mut self) {
        (self.tasks).abort(|id| *id == TaskId::Machines(MachinesTask::CodeTaken));
    }

    /// Waits for a machine to use the link code that works, if one does.
    /// While another link is being made the wait pauses, as that machine
    /// would look like one that used the code.
    fn wait_for_code(&mut self) {
        self.stop_waiting_for_code();
        let linking = self.machines.linking.as_ref().map(|link| &link.stage);
        let (Some(LinkCodeState::Works(code, _)), false) =
            (&self.machines.code, matches!(linking, Some(Stage::Linking)))
        else {
            return;
        };
        let code = code.clone();
        self.spawn_machines(
            MachinesTask::CodeTaken,
            async move |link| {
                (steps::code_taken(link.client(), &code).await).map_err(|error| error.to_string())
            },
            MachinesOutput::CodeTaken,
        );
    }

    fn open_link_code(&mut self, code: &LinkCode, reach: Reach) {
        let all = match reach {
            Reach::All => " --all",
            Reach::OnlyThis => "",
        };
        let command = format!("rho machines link {}{all}", code.minted.pairing);
        let others = (self.machines.listed.iter())
            .flat_map(|listed| &listed.machines)
            .any(links_others);
        let mut with = self.this_machine_name();
        if reach == Reach::All && others {
            with.push_str(" and your other machines");
        }
        let until = Clock::local().moment(code.minted.expires_at);
        let choice = InlineChoice::new(
            "Run on the new machine",
            format!(
                "Links it with {with}, with full access.\n{command}\nThe code works once, until {until}. Don't share it."
            ),
            vec![InlineChoiceOption::available("copy", 'c', "Copy command", "")],
        );
        if let Ok(choice) = choice {
            self.open_machines_choice(choice, MachinesChoice::LinkCode { command });
        }
    }

    /// The link code was used, or it no longer works.
    pub(super) fn finish_link_code(&mut self, result: Result<LinkedMachine, String>) {
        let Some(LinkCodeState::Works(code, reach)) = self.machines.code.take() else {
            return;
        };
        let showing = matches!(
            self.input_ui.composer(),
            ComposerMode::InlineChoice(modal)
                if matches!(
                    modal.pending,
                    InlineChoicePending::Machines(MachinesChoice::LinkCode { .. })
                )
        );
        match result {
            Ok(machine) => {
                let (this, name) = (self.this_machine_name(), shown(&machine.name));
                let said = format!("linked {this} and {name}");
                if showing {
                    if let ComposerMode::InlineChoice(modal) = self.input_ui.take_composer() {
                        self.restore_choice_parent_picker(modal.parent_picker);
                    }
                    self.set_status(said);
                } else {
                    self.insert_entry(&Entry::Notice(said));
                }
                self.read_machines();
            }
            Err(_) if Clock::local().now >= code.minted.expires_at => {
                if showing {
                    let (choice, answers) = expired_code().choice(reach);
                    self.open_machines_choice(choice, answers);
                }
            }
            Err(error) => self.insert_entry(&Entry::Error(error)),
        }
    }
}

#[cfg(test)]
#[path = "machines_linking_tests.rs"]
mod tests;
