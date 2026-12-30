//! `/machines`: the machines linked with this one, what each may do, and
//! linking another (`docs/mesh.md`).
//!
//! The pages are `/config`'s ([`ConfigPage`]), built by `machines_pages`
//! from what this module keeps; `machines_linking` links a machine. The
//! work is `app::machines_client`'s, as `rho machines` does it, and runs as
//! background tasks on the daemon connection the settings use. The daemon
//! doesn't tell of links that change, so they are read when a page opens
//! and after each change.

use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};

use rho_protocol::{
    DaemonId, LinkGrantFolders, LinkState, LinkedMachine, MeshGrantUpdateParams, MeshListResponse,
    PermissionMode,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinError;

use super::{
    background_tasks::{TaskId, UiOutput},
    config_row::ConfigRow,
    inline_choice::InlineChoiceOption,
    machines_linking::{LinkCodeState, LinkTarget, Linking, Reach, Stage, TRUST},
    settings_screen::ConfigPage,
    text_input::{TextInput, TextInputTarget},
    App, ComposerMode, Entry, InlineChoice, InlineChoiceModal, InlineChoicePending, UiPicker,
};
use crate::app::{
    daemon_client::Link,
    machines_client::{
        host_key::OfferedKey,
        join::Others,
        steps::{self, LinkCode, LinkFailure},
    },
};
use rho_other_agents::control_chars::{escape_controls, LineBreaks};

/// How soon the page reads the machines again while one is connecting: a
/// person watches it, and each read, with the one of what syncs, asks only
/// this machine's daemon.
const CONNECTING_POLL: Duration = Duration::from_secs(2);

/// What the `/machines` pages show.
#[derive(Default)]
pub(super) struct MachinesUi {
    /// This machine and the linked ones, as last read.
    pub(super) listed: Option<MeshListResponse>,
    /// The last link made or tried since the TUI started.
    pub(super) linking: Option<Linking>,
    /// The link code shown last, while it works.
    pub(super) code: Option<LinkCodeState>,
}

/// A row of a `/machines` page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "machines", rename_all = "snake_case")]
pub(super) enum MachineRow {
    /// Does nothing but close the page; `of` keeps rows apart.
    Close {
        of: String,
    },
    /// Opens a linked machine's page.
    Machine {
        id: DaemonId,
    },
    /// Opens the page that lists what to link.
    LinkMachine,
    /// Opens the page of the link under way.
    Linking,
    /// Links an ssh host.
    Host {
        host: String,
    },
    EnterTarget,
    ShowCode,
    /// Opens the page of what a machine may do here.
    Access {
        id: DaemonId,
    },
    Unlink {
        id: DaemonId,
    },
    Allow {
        id: DaemonId,
        change: Change,
    },
    EnterFolders {
        id: DaemonId,
    },
    /// Shows what fixes a link that failed, or the host key to trust.
    Review,
    /// Links with the other machines again; `of` keeps rows apart.
    RetryOthers {
        of: String,
    },
}

/// One change to what a machine may do here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Change {
    NoSessions,
    UpTo(PermissionMode),
    AnyFolder,
}

/// What a line typed on a `/machines` page is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MachinesInput {
    /// An ssh host, or a link code.
    Target,
    /// The folders the machine `id` may work in.
    Folders { id: DaemonId },
}

/// What a choice on a `/machines` page answers.
#[derive(Debug)]
pub(super) enum MachinesChoice {
    /// Which machines to link `target` with.
    LinkAccess {
        target: LinkTarget,
    },
    /// Whether to trust an ssh host's key.
    Trust {
        key: Box<OfferedKey>,
    },
    /// What to do about a link that failed: each option's fix, by index,
    /// and what the machine is to be linked with.
    Failure {
        fixes: Vec<Fix>,
        reach: Reach,
    },
    /// What to do with a link code: it can only be copied.
    LinkCode {
        command: String,
    },
    Unlink {
        id: DaemonId,
        name: String,
    },
}

/// What a person can do about a link that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Fix {
    Copy(String),
    ShowCode,
    Retry,
}

/// The background work of `/machines`; at most one of each runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MachinesTask {
    List,
    Link,
    LinkOthers,
    OfferCode,
    CodeTaken,
    Change,
}

/// What that work came to.
pub(super) enum MachinesOutput {
    Listed(Result<MeshListResponse, String>),
    /// `notes` are what a person should know of either machine's bridge.
    Linked {
        notes: Vec<String>,
        result: Result<LinkedMachine, LinkFailure>,
    },
    LinkedOthers(Result<Others, LinkFailure>),
    /// `notes` as in [`Self::Linked`].
    Code {
        notes: Vec<String>,
        result: Result<LinkCode, String>,
    },
    CodeTaken(Result<LinkedMachine, String>),
    /// A change was made, as this says.
    Changed(Result<String, String>),
    /// Said in the conversation: the other machine may need unlinking too.
    Unlinked(Result<String, String>),
}

/// `name`, which another machine chose, as text that can't act on the
/// terminal.
pub(super) fn shown(name: &str) -> String {
    escape_controls(name, LineBreaks::Escape)
}

/// The value that keeps things as they are in the choice to unlink.
const KEEP: &str = "keep";
const UNLINK: &str = "unlink";

impl App {
    pub(super) fn execute_machines_command(&mut self) {
        if let Some(picker) = self.config_page_picker(&ConfigPage::Machines) {
            self.set_status_quiet(picker.title.clone());
            self.input_ui.set_composer(ComposerMode::Picker(picker));
        }
        self.read_machines();
    }

    /// Reads the machines now. A read under way may have missed what just
    /// changed.
    pub(super) fn read_machines(&mut self) {
        (self.tasks).abort(|id| *id == TaskId::Machines(MachinesTask::List));
        self.read_machines_after(Duration::ZERO);
    }

    fn read_machines_after(&mut self, delay: Duration) {
        self.spawn_machines(
            MachinesTask::List,
            async move |link| {
                tokio::time::sleep(delay).await;
                let listed = steps::list(link.client()).await;
                listed.map_err(|error| error.to_string())
            },
            MachinesOutput::Listed,
        );
    }

    /// Runs `work` as `task`, on the daemon connection the settings use, and
    /// applies its result as `output` wraps it. `false`, having said why,
    /// when it can't: without a daemon, or while `task` still runs.
    pub(super) fn spawn_machines<T, E, F>(
        &mut self,
        task: MachinesTask,
        work: impl FnOnce(Arc<Link>) -> F + Send + 'static,
        output: impl FnOnce(Result<T, E>) -> MachinesOutput + Send + 'static,
    ) -> bool
    where
        T: Send + 'static,
        E: From<String> + Send + 'static,
        F: Future<Output = Result<T, E>> + Send + 'static,
    {
        if self.tasks.contains(|id| *id == TaskId::Machines(task)) {
            self.set_status("still working on the last change; try again");
            return false;
        }
        let Some(link) = self.info.session.daemon.settings_link() else {
            self.insert_entry(&Entry::Error(
                "could not reach the machines: not connected to the rho daemon".into(),
            ));
            return false;
        };
        self.tasks.spawn(
            TaskId::Machines(task),
            async move { work(link).await },
            move |result: Result<Result<T, E>, JoinError>| {
                let result = result.unwrap_or_else(|error| Err(E::from(error.to_string())));
                UiOutput::Machines(Box::new(output(result))).into()
            },
        );
        true
    }

    /// Applies what a task came to. Returns whether the screen changed.
    pub(super) fn apply_machines(&mut self, output: MachinesOutput) -> bool {
        if let MachinesOutput::Listed(_) = output {
            // What syncs depends on the links too: who may, and who is away.
            self.read_sync();
        }
        match output {
            MachinesOutput::Listed(Ok(listed)) => {
                let connecting = (listed.machines.iter())
                    .any(|machine| matches!(machine.state, LinkState::Connecting));
                // Nothing is left to do about a machine unlinked since.
                self.machines.linking.take_if(|link| {
                    !link.runs()
                        && matches!(&link.stage, Stage::Joined { machine, .. }
                            if !listed.machines.iter().any(|m| m.identity.id == machine.identity.id))
                });
                self.machines.listed = Some(listed);
                if connecting && self.on_machines_page() {
                    self.read_machines_after(CONNECTING_POLL);
                }
            }
            MachinesOutput::Listed(Err(error)) => self.insert_entry(&Entry::Error(error)),
            MachinesOutput::Linked { notes, result } => {
                self.say_notes(notes);
                self.finish_link(result);
            }
            MachinesOutput::LinkedOthers(result) => self.finish_link_others(result),
            MachinesOutput::Code { notes, result } => {
                self.say_notes(notes);
                self.show_link_code(result);
            }
            MachinesOutput::CodeTaken(result) => self.finish_link_code(result),
            MachinesOutput::Changed(result) => {
                match result {
                    Ok(changed) => self.set_status(changed),
                    Err(error) => self.insert_entry(&Entry::Error(error)),
                }
                self.read_machines();
            }
            MachinesOutput::Unlinked(result) => {
                self.insert_entry(&match result {
                    Ok(unlinked) => Entry::Notice(unlinked),
                    Err(error) => Entry::Error(error),
                });
                self.read_machines();
            }
        }
        if self.on_machines_picker() {
            self.refresh_open_config_page();
        }
        true
    }

    /// Puts what a person should know of a machine's bridge in the
    /// conversation.
    pub(super) fn say_notes(&mut self, notes: Vec<String>) {
        for note in notes {
            self.insert_entry(&Entry::Notice(shown(&note)));
        }
    }

    /// Whether a list of `/machines` is open, with nothing over it.
    pub(super) fn on_machines_picker(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker)
                if picker.config_page().is_some_and(|page| page.is_about_machines())
        )
    }

    /// Whether any page of `/machines` is open, or one that goes back there,
    /// as a question about syncing or `/config` may.
    pub(super) fn on_machines_page(&self) -> bool {
        let goes_back = |picker: &UiPicker| {
            (picker.with_parents()).any(|page| {
                page.config_page()
                    .is_some_and(|page| page.is_about_machines())
            })
        };
        match self.input_ui.composer() {
            ComposerMode::Picker(picker) => goes_back(picker),
            ComposerMode::InlineChoice(modal) => {
                matches!(modal.pending, InlineChoicePending::Machines(_))
                    || modal.parent_picker.as_deref().is_some_and(goes_back)
            }
            ComposerMode::TextInput(input) => {
                matches!(input.target, TextInputTarget::Machines { .. })
                    || input.return_picker().is_some_and(goes_back)
            }
            _ => false,
        }
    }

    pub(super) fn linked_machine(&self, id: &DaemonId) -> Option<&LinkedMachine> {
        let listed = self.machines.listed.as_ref()?;
        (listed.machines.iter()).find(|machine| machine.identity.id == *id)
    }

    /// What this machine calls itself, once read.
    pub(super) fn this_machine_name(&self) -> String {
        (self.machines.listed.as_ref()).map_or_else(
            || "this machine".to_owned(),
            |listed| shown(&listed.this_machine.name),
        )
    }

    pub(super) fn commit_machine_row(&mut self, row: MachineRow) -> anyhow::Result<()> {
        match row {
            MachineRow::Close { .. } => self.close_value_page(),
            MachineRow::Machine { id } => self.open_config_page(ConfigPage::Machine { id }),
            MachineRow::LinkMachine => self.open_config_page(ConfigPage::LinkMachine),
            MachineRow::Linking => {
                self.open_config_page(ConfigPage::Linking);
                self.see_link_result();
            }
            MachineRow::Host { host } => self.ask_link_access(LinkTarget::Host(host))?,
            MachineRow::EnterTarget => self.open_machines_input(
                MachinesInput::Target,
                "host or link code".into(),
                String::new(),
            ),
            MachineRow::ShowCode => self.request_link_code(Reach::All),
            MachineRow::Access { id } => self.open_config_page(ConfigPage::MachineAccess { id }),
            MachineRow::Unlink { id } => self.ask_unlink(id)?,
            MachineRow::Allow { id, change } => {
                let update = MeshGrantUpdateParams::new(id.to_string());
                let update = match change {
                    Change::NoSessions => update.with_sessions(false),
                    Change::UpTo(mode) => update.with_sessions(true).with_max_permission_mode(mode),
                    Change::AnyFolder => update.with_folders(LinkGrantFolders::Any),
                };
                self.change_access(&id, update);
            }
            MachineRow::EnterFolders { id } => {
                let folders = (self.linked_machine(&id))
                    .and_then(|machine| machine.may_here.folders.as_ref())
                    .map(|folders| shell_words::join(folders.iter().map(|f| f.to_string_lossy())))
                    .unwrap_or_default();
                self.open_machines_input(
                    MachinesInput::Folders { id },
                    "folders, separated by spaces".into(),
                    folders,
                );
            }
            MachineRow::Review => self.review_link_failure(),
            MachineRow::RetryOthers { .. } => self.link_with_others(),
        }
        Ok(())
    }

    fn open_machines_input(&mut self, input: MachinesInput, label: String, value: String) {
        self.open_input_over_page(TextInput::machines(input, label, value));
    }

    /// Takes the line typed for `input`; one that can't be used stays.
    pub(super) fn commit_machines_input(
        &mut self,
        input: MachinesInput,
        text: &str,
    ) -> anyhow::Result<()> {
        match input {
            MachinesInput::Target => match LinkTarget::parse(text) {
                Ok(target) => {
                    self.close_setting_input();
                    self.ask_link_access(target)?;
                }
                Err(why) => self.insert_entry(&Entry::Error(format!("could not link: {why}"))),
            },
            MachinesInput::Folders { id } => match folders(text) {
                Ok(folders) => {
                    self.close_setting_input();
                    let update = MeshGrantUpdateParams::new(id.to_string())
                        .with_folders(LinkGrantFolders::Only { folders });
                    self.change_access(&id, update);
                }
                Err(why) => {
                    self.insert_entry(&Entry::Error(format!("could not set the folders: {why}")));
                }
            },
        }
        Ok(())
    }

    fn change_access(&mut self, id: &DaemonId, update: MeshGrantUpdateParams) {
        let Some(name) = self.linked_machine(id).map(|machine| shown(&machine.name)) else {
            return;
        };
        self.spawn_machines(
            MachinesTask::Change,
            async move |link| {
                steps::change_access(link.client(), &name, &update)
                    .await
                    .map(|_| format!("changed what {name} may do"))
                    .map_err(|error| error.to_string())
            },
            MachinesOutput::Changed,
        );
    }

    fn ask_unlink(&mut self, id: DaemonId) -> anyhow::Result<()> {
        let Some(name) = self.linked_machine(&id).map(|machine| shown(&machine.name)) else {
            return Ok(());
        };
        let choice = InlineChoice::new(
            format!("Unlink {name}?"),
            format!(
                "Agents on {name} and {} can no longer use each other.",
                self.this_machine_name()
            ),
            vec![
                InlineChoiceOption::available(KEEP, 'k', format!("Keep {name} linked"), ""),
                InlineChoiceOption::available(UNLINK, 'u', format!("Unlink {name}"), ""),
            ],
        )?;
        self.open_machines_choice(choice, MachinesChoice::Unlink { id, name });
        Ok(())
    }

    /// Opens `choice` over the open page, or over the page under the choice
    /// that is open.
    pub(super) fn open_machines_choice(&mut self, choice: InlineChoice, answers: MachinesChoice) {
        let parent_picker = match self.input_ui.take_composer() {
            ComposerMode::Picker(picker) => Some(Box::new(picker)),
            ComposerMode::InlineChoice(modal) => modal.parent_picker,
            _ => None,
        };
        self.set_status_quiet(choice.title.clone());
        self.input_ui
            .set_composer(ComposerMode::InlineChoice(InlineChoiceModal {
                choice,
                pending: InlineChoicePending::Machines(answers),
                parent_picker,
            }));
    }

    /// Does what the person picked. A choice that only copied stays open.
    pub(super) fn submit_machines_choice(
        &mut self,
        value: &str,
        choice: InlineChoice,
        answers: MachinesChoice,
        parent: Option<Box<UiPicker>>,
    ) {
        let copies = match &answers {
            MachinesChoice::LinkCode { command } => Some(command.clone()),
            MachinesChoice::Failure { fixes, .. } => match fix(fixes, value) {
                Some(Fix::Copy(command)) => Some(command.clone()),
                Some(Fix::ShowCode | Fix::Retry) | None => None,
            },
            MachinesChoice::LinkAccess { .. }
            | MachinesChoice::Trust { .. }
            | MachinesChoice::Unlink { .. } => None,
        };
        if let Some(command) = copies {
            self.copy_text(&command, std::time::Instant::now());
            self.input_ui
                .set_composer(ComposerMode::InlineChoice(InlineChoiceModal {
                    choice,
                    pending: InlineChoicePending::Machines(answers),
                    parent_picker: parent,
                }));
            return;
        }
        self.restore_choice_parent_picker(parent);
        match answers {
            MachinesChoice::LinkAccess { target } => self.start_link(target, value),
            MachinesChoice::Trust { key } => {
                if value == TRUST {
                    self.retry_link(Some(key));
                }
            }
            MachinesChoice::Failure { fixes, reach } => match fix(&fixes, value) {
                Some(Fix::ShowCode) => self.request_link_code(reach),
                Some(Fix::Retry) => self.retry_link(/*trust*/ None),
                Some(Fix::Copy(_)) | None => {}
            },
            MachinesChoice::LinkCode { .. } => {}
            MachinesChoice::Unlink { id, name } => {
                if value == UNLINK {
                    let this = self.this_machine_name();
                    self.spawn_machines(
                        MachinesTask::Change,
                        async move |link| {
                            let there = steps::unlink_machine(link.client(), &name, &id)
                                .await
                                .map_err(|error| error.to_string())?;
                            Ok::<_, String>(if there {
                                format!("unlinked {name}")
                            } else {
                                format!("unlinked {name}; unlink {this} on {name} too")
                            })
                        },
                        MachinesOutput::Unlinked,
                    );
                }
            }
        }
    }
}

/// The fix `value`, an option's value, stands for.
fn fix<'a>(fixes: &'a [Fix], value: &str) -> Option<&'a Fix> {
    fixes.get(value.parse::<usize>().ok()?)
}

/// The folders `text` lists, as a shell takes them, `~` this person's home.
/// The daemon checks that each is one.
fn folders(text: &str) -> Result<Vec<PathBuf>, String> {
    // A shell's escape separates folders on Windows, where `/` does too.
    let text = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    };
    let words = shell_words::split(&text).map_err(|error| error.to_string())?;
    if words.is_empty() {
        return Err("enter at least one".into());
    }
    let home = rho_other_agents::paths::home_dir();
    (words.into_iter())
        .map(|word| {
            let under = match word.as_str() {
                "~" => Some(""),
                word => word.strip_prefix("~/"),
            };
            let folder = match (under, &home) {
                (Some(under), Some(home)) => home.join(under),
                _ => PathBuf::from(&word),
            };
            if folder.is_absolute() {
                Ok(folder)
            } else {
                Err(format!("{word} isn't a full path"))
            }
        })
        .collect()
}

impl From<MachineRow> for ConfigRow {
    fn from(row: MachineRow) -> Self {
        Self::Machine(row)
    }
}

#[cfg(all(test, windows))]
#[path = "machines_windows_tests.rs"]
mod windows_tests;
