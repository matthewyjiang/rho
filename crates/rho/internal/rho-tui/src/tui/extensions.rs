//! `/extensions` uses the session's daemon, including before the first prompt.
//! A response belongs to one opening of the picker, not a later visit.

mod install;
mod pages;
mod settings;

use rho_daemon_link::daemon_client::Daemon;
use rho_protocol::{
    methods::{
        ExtensionsApply, ExtensionsList, ExtensionsPrepare, ExtensionsSetEnabled,
        ExtensionsSetSetting,
    },
    ExtensionsListParams, ExtensionsListResponse, ExtensionsPrepareParams,
    ExtensionsPrepareResponse, ExtensionsSetEnabledParams,
};
use tokio::sync::watch;
use uuid::Uuid;

use super::{
    daemon_events::DaemonView,
    daemon_failure::ask_on,
    daemon_requests::{on_connection, Target, LOST},
    App, ComposerMode, Entry, InlineChoicePending, UiPicker,
};
pub(super) use install::Input;
pub(super) use pages::Page;
pub(super) use settings::Edit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Change {
    name: String,
    params: ExtensionsSetEnabledParams,
    filter: String,
}

impl Change {
    pub(super) fn revoke(self) -> Self {
        Self {
            params: ExtensionsSetEnabledParams::disable(self.params.workspace, self.params.id),
            ..self
        }
    }

    fn verb(&self) -> &'static str {
        if self.params.enabled {
            "turn on"
        } else {
            "turn off"
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Request {
    List(ExtensionsListParams),
    Prepare(ExtensionsPrepareParams),
    Apply(Box<install::Apply>),
    Set(Change),
    Setting(Box<Edit>),
}

#[derive(Clone, Debug, PartialEq)]
enum Response {
    Prepared(ExtensionsPrepareResponse),
    List(ExtensionsListResponse),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Update {
    ticket: Uuid,
    request: Request,
    result: Result<Response, String>,
}

impl Request {
    pub(super) async fn answer(
        self,
        ticket: Uuid,
        target: &mut watch::Receiver<Target>,
        daemon: &Daemon,
    ) -> DaemonView {
        let request = &self;
        let answer = on_connection(target, daemon, |link| async move {
            match request {
                Self::Prepare(params) => {
                    return ask_on::<ExtensionsPrepare>(&link, params)
                        .await
                        .map(Response::Prepared)
                }
                Self::Apply(apply) => ask_on::<ExtensionsApply>(&link, &apply.params).await,
                Self::List(params) => ask_on::<ExtensionsList>(&link, params).await,
                Self::Setting(edit) => ask_on::<ExtensionsSetSetting>(&link, &edit.params).await,
                Self::Set(change) => ask_on::<ExtensionsSetEnabled>(&link, &change.params).await,
            }
            .map(Response::List)
        })
        .await;
        let result = match answer {
            Some(answer) => answer.map_err(|error| error.to_string()),
            None => Err(LOST.to_owned()),
        };
        DaemonView::Extensions(Box::new(Update {
            ticket,
            request: self,
            result,
        }))
    }

    fn failure(&self, error: &str) -> Entry {
        let action = match self {
            Self::Prepare(_) => "check extension".to_owned(),
            Self::Apply(apply) => format!("{} extension", apply.words.action.to_ascii_lowercase()),
            Self::List(_) => "load extensions".to_owned(),
            Self::Setting(edit) => format!("save {}", edit.params.key.escape_debug()),
            Self::Set(change) => format!("{} extension {}", change.verb(), change.name),
        };
        Entry::Error(format!("could not {action}: {}", settings::plain(error)))
    }
}

impl App {
    pub(super) fn open_extensions(&mut self) {
        let workspace = self.info.session.daemon.workspace().to_owned();
        self.request_extensions(Request::List(ExtensionsListParams::new(Some(workspace))));
    }

    pub(super) fn change_extension(&mut self, change: Change) {
        self.request_extensions(Request::Set(change));
    }

    fn request_extensions(&mut self, request: Request) {
        let ticket = Uuid::new_v4();
        let loading = match &request {
            Request::Prepare(_) => "Checking extension…",
            Request::Apply(apply) => apply.words.progress,
            Request::List(_) => "Loading extensions…",
            Request::Set(change) if change.params.enabled => "Turning on…",
            Request::Set(_) => "Turning off…",
            Request::Setting(_) => "Saving…",
        };
        let pending = UiPicker::extensions("Extensions", Vec::new(), Page::Pending(ticket))
            .with_empty_message(loading)
            .with_confirm_verb("close");
        if matches!(request, Request::Prepare(_)) {
            self.open_child_picker(pending);
        } else {
            self.input_ui.set_composer(ComposerMode::Picker(pending));
        }
        self.set_status_quiet(loading);
        if let Err(error) = self.info.session.daemon.extensions(ticket, request.clone()) {
            self.show_extensions(Update {
                ticket,
                request,
                result: Err(error.to_string()),
            });
        }
    }

    pub(super) fn show_extensions(&mut self, update: Update) {
        let open = matches!(self.input_ui.composer(), ComposerMode::Picker(picker)
            if picker.extension_page() == Some(&Page::Pending(update.ticket)));
        if !open && matches!(update.request, Request::List(_) | Request::Prepare(_)) {
            return;
        }
        let response = match update.result {
            Ok(Response::List(response)) => response,
            Ok(Response::Prepared(response)) => {
                let Request::Prepare(params) = update.request else {
                    unreachable!()
                };
                self.show_prepared(params, Ok(response));
                return;
            }
            Err(error) => {
                if let Request::Prepare(params) = update.request {
                    self.show_prepared(params, Err(error));
                    return;
                }
                if open {
                    self.input_ui.set_composer(ComposerMode::Input);
                    self.set_status("error");
                }
                self.insert_entry(&update.request.failure(&error));
                return;
            }
        };
        let picker = match update.request {
            Request::Prepare(_) => unreachable!("prepare returns a review or selection"),
            Request::Apply(apply) => {
                let verb = apply.words.completed;
                self.set_status(format!("{verb} {}", apply.name));
                if !open {
                    return;
                }
                let mut picker = pages::list(apply.params.request.workspace, response);
                Self::restore_picker_position(&mut picker, &apply.id, String::new());
                picker
            }
            Request::List(params) => {
                self.set_status_quiet("Extensions");
                pages::list(params.workspace, response)
            }
            Request::Setting(edit) => {
                let verb = if edit.params.value.is_some() {
                    "saved"
                } else {
                    "reset"
                };
                self.set_status(format!("{verb} {}", edit.params.key.escape_debug()));
                if !open {
                    return;
                }
                edit.restore(response)
            }
            Request::Set(change) => {
                let state = if change.params.enabled { "on" } else { "off" };
                self.set_status(format!("extension {} is {state}", change.name));
                if !open {
                    return;
                }
                let mut picker = pages::list(change.params.workspace, response);
                Self::restore_picker_position(&mut picker, &change.params.id, change.filter);
                picker
            }
        };
        self.input_ui.set_composer(ComposerMode::Picker(picker));
    }

    pub(super) fn commit_extension(&mut self, page: Page, value: &str) -> anyhow::Result<()> {
        let ComposerMode::Picker(picker) = self.input_ui.composer() else {
            return Ok(());
        };
        let selected = match page {
            Page::Pending(_) => return Ok(()),
            Page::List {
                workspace, project, ..
            } if value == pages::ADD => {
                self.open_extension_source(workspace, project);
                return Ok(());
            }
            Page::Scope { workspace, source } => {
                let origin = match value {
                    "user" => rho_protocol::ExtensionOrigin::User,
                    "project" => rho_protocol::ExtensionOrigin::Project,
                    _ => return Ok(()),
                };
                self.prepare_add(workspace, source, origin);
                return Ok(());
            }
            Page::Packages(mut params) => {
                if let rho_protocol::ExtensionAction::Add { path, .. } = &mut params.action {
                    *path = Some(value.to_owned());
                    self.request_extensions(Request::Prepare(params));
                }
                return Ok(());
            }
            Page::Review(apply) => {
                if value == "apply" {
                    self.request_extensions(Request::Apply(apply));
                } else {
                    self.pop_picker_level();
                }
                return Ok(());
            }
            Page::List {
                workspace, entries, ..
            } => {
                let Some(entry) = entries.iter().find(|item| item.id == value) else {
                    return Ok(());
                };
                let selected = pages::Selected {
                    workspace,
                    entry: entry.clone().into(),
                    filter: picker.filter.clone(),
                };
                if pages::has_actions(entry) {
                    self.open_child_picker(selected.manage());
                    return Ok(());
                }
                selected
            }
            Page::Manage(selected) if matches!(value, pages::UPDATE | pages::REMOVE) => {
                let id = selected.entry.id.clone();
                let action = if value == pages::UPDATE {
                    rho_protocol::ExtensionAction::Update { id }
                } else {
                    rho_protocol::ExtensionAction::Remove { id }
                };
                self.request_extensions(Request::Prepare(ExtensionsPrepareParams::new(
                    selected.workspace,
                    action,
                )));
                return Ok(());
            }
            Page::Manage(selected) if value == pages::SETTINGS => {
                self.open_child_picker(selected.settings());
                return Ok(());
            }
            Page::Manage(selected) => selected,
            Page::Settings(selected) => {
                self.edit_extension_setting(selected, value, picker.filter.clone());
                return Ok(());
            }
            Page::Choices { edit, options } => {
                if let Some(choice) = options.get(picker.selected) {
                    self.request_extensions(edit.save(Some(choice.clone())));
                }
                return Ok(());
            }
        };
        let pages::Selected {
            workspace,
            entry,
            filter,
        } = selected;
        let name = entry.display_name.escape_debug().to_string();
        match pages::Action::for_entry(&entry) {
            pages::Action::Close => {
                self.input_ui.set_composer(ComposerMode::Input);
                self.set_status(self.busy_status_label());
            }
            pages::Action::Disable => self.change_extension(Change {
                name,
                filter,
                params: ExtensionsSetEnabledParams::disable(workspace, entry.id.clone()),
            }),
            pages::Action::Enable | pages::Action::Review => {
                let (Some(revision), Some(definition)) = (&entry.revision, &entry.definition)
                else {
                    return Ok(());
                };
                let choice = pages::confirmation(&name, &entry.status, definition)?;
                let change = Change {
                    name,
                    filter,
                    params: ExtensionsSetEnabledParams::enable(
                        workspace,
                        entry.id.clone(),
                        revision.clone(),
                    ),
                };
                self.open_choice_over_picker(
                    choice,
                    InlineChoicePending::EnableExtension(change),
                    "confirm extension",
                )?;
            }
        }
        Ok(())
    }
}
