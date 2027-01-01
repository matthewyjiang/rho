//! `/extensions` uses the session's daemon, including before the first prompt.
//! A response belongs to one opening of the picker, not a later visit.

mod pages;

use rho_daemon_link::daemon_client::Daemon;
use rho_protocol::{
    methods::{ExtensionsList, ExtensionsSetEnabled},
    ExtensionsListParams, ExtensionsListResponse, ExtensionsSetEnabledParams,
};
use tokio::sync::watch;
use uuid::Uuid;

use super::{
    daemon_events::DaemonView,
    daemon_failure::ask_on,
    daemon_requests::{on_connection, Target, LOST},
    App, ComposerMode, Entry, InlineChoicePending, UiPicker,
};
pub(super) use pages::Page;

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
            "enable"
        } else {
            "disable"
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Request {
    List(ExtensionsListParams),
    Set(Change),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Update {
    ticket: Uuid,
    request: Request,
    result: Result<ExtensionsListResponse, String>,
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
                Self::List(params) => ask_on::<ExtensionsList>(&link, params).await,
                Self::Set(change) => ask_on::<ExtensionsSetEnabled>(&link, &change.params).await,
            }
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
            Self::List(_) => "load extensions".to_owned(),
            Self::Set(change) => format!("{} extension {}", change.verb(), change.name),
        };
        Entry::Error(format!("could not {action}: {error}"))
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
        if let Err(error) = self.info.session.daemon.extensions(ticket, request.clone()) {
            self.input_ui.set_composer(ComposerMode::Input);
            self.set_status("error");
            self.insert_entry(&request.failure(&error.to_string()));
            return;
        }
        let loading = match request {
            Request::List(_) => "Loading extensions…",
            Request::Set(change) if change.params.enabled => "Enabling…",
            Request::Set(_) => "Disabling…",
        };
        self.input_ui.set_composer(ComposerMode::Picker(
            UiPicker::extensions("Extensions", Vec::new(), Page::Pending(ticket))
                .with_empty_message(loading)
                .with_confirm_verb("close"),
        ));
        self.set_status_quiet(loading);
    }

    pub(super) fn show_extensions(&mut self, update: Update) {
        let open = matches!(self.input_ui.composer(), ComposerMode::Picker(picker)
            if picker.extension_page() == Some(&Page::Pending(update.ticket)));
        if !open && matches!(update.request, Request::List(_)) {
            return;
        }
        let response = match update.result {
            Ok(response) => response,
            Err(error) => {
                if open {
                    self.input_ui.set_composer(ComposerMode::Input);
                    self.set_status("error");
                }
                self.insert_entry(&update.request.failure(&error));
                return;
            }
        };
        let picker = match update.request {
            Request::List(params) => {
                self.set_status_quiet("Extensions");
                pages::list(params.workspace, response.entries)
            }
            Request::Set(change) => {
                let state = if change.params.enabled {
                    "enabled"
                } else {
                    "disabled"
                };
                self.set_status(format!("extension {} {state}", change.name));
                if !open {
                    return;
                }
                let mut picker = pages::list(change.params.workspace, response.entries);
                Self::restore_picker_position(&mut picker, &change.params.id, change.filter);
                picker
            }
        };
        self.input_ui.set_composer(ComposerMode::Picker(picker));
    }

    pub(super) fn commit_extension(&mut self, page: Page, value: &str) -> anyhow::Result<()> {
        let Page::List { workspace, entries } = page else {
            return Ok(());
        };
        let ComposerMode::Picker(list) = self.input_ui.composer() else {
            return Ok(());
        };
        let Some(entry) = entries.iter().find(|item| item.id == value) else {
            return Ok(());
        };
        let name = entry.display_name.escape_debug().to_string();
        let filter = list.filter.clone();
        match pages::Action::for_entry(entry) {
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
