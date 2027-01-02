//! A source is resolved by the daemon. Only the review page holds an apply
//! request, bound to both the exact query and the revision the user saw.

use std::path::PathBuf;

use rho_protocol::{
    ExtensionAction, ExtensionOrigin, ExtensionReview, ExtensionsApplyParams,
    ExtensionsPrepareParams, ExtensionsPrepareResponse,
};

use super::{pages, settings, Edit, Page, Request};
use crate::tui::{
    picker::{DetailBlock, DetailField, DetailSheet, DetailTone, OverlayShape},
    text_input::TextInput,
    App, ComposerMode, PickerItem, UiPicker,
};

const ALL_PROJECTS: &str = "All projects";
const ONLY_PROJECT: &str = "Only this project";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Input {
    Setting(Box<Edit>),
    Source {
        workspace: Option<PathBuf>,
        project: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Apply {
    pub(super) params: ExtensionsApplyParams,
    pub(super) id: String,
    pub(super) name: String,
    pub(super) words: Words,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Words {
    pub(super) action: &'static str,
    pub(super) progress: &'static str,
    pub(super) completed: &'static str,
}

impl Words {
    const ADD: Self = Self {
        action: "Add",
        progress: "Adding extension…",
        completed: "added",
    };
    const UPDATE: Self = Self {
        action: "Update",
        progress: "Updating extension…",
        completed: "updated",
    };
    const REMOVE: Self = Self {
        action: "Remove",
        progress: "Removing extension…",
        completed: "removed",
    };
}

impl App {
    pub(super) fn open_extension_source(
        &mut self,
        workspace: Option<PathBuf>,
        project: Option<PathBuf>,
    ) {
        self.open_input_over_page(TextInput::extension(
            Input::Source { workspace, project },
            "Add extension".into(),
            String::new(),
            "Add: rtk, owner/repo, Git URL, ./file.star".into(),
            /*hint*/ None,
        ));
    }

    pub(in crate::tui) fn commit_extension_input(&mut self, input: Input, text: String) {
        match input {
            Input::Setting(edit) => self.commit_extension_setting(edit, text),
            Input::Source { workspace, project } => {
                if text.trim().is_empty() {
                    return;
                }
                self.close_setting_input();
                let Some(project) = project else {
                    self.prepare_add(workspace, text, ExtensionOrigin::User);
                    return;
                };
                let folder = project.to_string_lossy().escape_debug().to_string();
                let items = vec![
                    PickerItem::new(
                        format!("{ALL_PROJECTS} (~/.rho/extensions/)"),
                        "user".into(),
                    ),
                    PickerItem::new(format!("{ONLY_PROJECT} ({folder})"), "project".into()),
                ];
                self.open_child_picker(
                    pages::overlay(
                        "scope",
                        "Where should it apply?",
                        items,
                        Page::Scope {
                            workspace,
                            source: text,
                        },
                    )
                    .with_overlay_shape(OverlayShape::Compact)
                    .with_overlay_notes(Some("Add extension".into()), /*footnote*/ None)
                    .with_confirm_verb("continue"),
                );
            }
        }
    }

    pub(super) fn prepare_add(
        &mut self,
        workspace: Option<PathBuf>,
        source: String,
        origin: ExtensionOrigin,
    ) {
        self.request_extensions(Request::Prepare(ExtensionsPrepareParams::new(
            workspace,
            ExtensionAction::Add {
                source,
                path: None,
                git_ref: None,
                origin,
            },
        )));
    }

    pub(super) fn show_prepared(
        &mut self,
        params: ExtensionsPrepareParams,
        response: Result<ExtensionsPrepareResponse, String>,
    ) {
        self.pop_picker_level();
        let ComposerMode::Picker(mut parent) = self.input_ui.take_composer() else {
            return;
        };
        // A new check supersedes the previous result, even on Cancel.
        if matches!(parent.extension_page(), Some(Page::Manage(_))) {
            parent.clear_error();
            parent = parent.with_overlay_notes(/*subtitle*/ None, /*footnote*/ None);
        }
        let response = match response {
            Ok(response) => response,
            Err(error) => return self.prepare_failed(parent, params, &error),
        };
        let page = match (&params.action, response) {
            (ExtensionAction::Add { .. }, ExtensionsPrepareResponse::Select { names }) => {
                let items = names
                    .into_iter()
                    .map(|name| PickerItem::new(name.escape_debug().to_string(), name))
                    .collect();
                UiPicker::extensions("Choose extension", items, Page::Packages(params))
                    .with_confirm_verb("review")
            }
            (
                ExtensionAction::Update { id },
                ExtensionsPrepareResponse::Unchanged { id: returned },
            ) if *id == returned => {
                let note = format!("{} is up to date", parent.title);
                self.input_ui.set_composer(ComposerMode::Picker(
                    parent.with_overlay_notes(/*subtitle*/ None, Some(note)),
                ));
                return;
            }
            (
                ExtensionAction::Update { id },
                ExtensionsPrepareResponse::Edited { id: returned, path },
            ) if *id == returned => {
                let detail = DetailSheet {
                    blocks: vec![
                        DetailBlock::Error("You edited this copy, so Rho won't replace it.".into()),
                        DetailBlock::Paragraph(
                            "To get the new version, move your file out of the extensions \
                             folder, then add the extension again."
                                .into(),
                        ),
                        DetailBlock::Paragraph(String::new()),
                        DetailBlock::Paragraph(path.to_string_lossy().escape_debug().to_string()),
                    ],
                };
                self.show_update_problem(parent, "Local edits prevent this update", detail);
                return;
            }
            (action, ExtensionsPrepareResponse::Review { preview }) => {
                let (origin, words) = match (action, parent.extension_page(), &preview.update) {
                    (ExtensionAction::Add { origin, .. }, _, None) => (*origin, Words::ADD),
                    (ExtensionAction::Remove { id }, Some(Page::Manage(selected)), None)
                        if *id == preview.id =>
                    {
                        (selected.entry.origin, Words::REMOVE)
                    }
                    (ExtensionAction::Update { id }, Some(Page::Manage(selected)), Some(_))
                        if *id == preview.id =>
                    {
                        (selected.entry.origin, Words::UPDATE)
                    }
                    _ => {
                        return self.prepare_failed(
                            parent,
                            params,
                            "Rho did not return update details",
                        )
                    }
                };
                review(params, origin, *preview, words)
            }
            _ => return self.prepare_failed(parent, params, "Not yet supported"),
        };
        self.set_status_quiet(page.title.clone());
        self.input_ui
            .set_composer(ComposerMode::Picker(page.with_parent(parent)));
    }

    fn prepare_failed(&mut self, parent: UiPicker, params: ExtensionsPrepareParams, error: &str) {
        if matches!(params.action, ExtensionAction::Update { .. }) {
            self.show_update_problem(
                parent,
                "Could not check for updates",
                DetailSheet {
                    blocks: vec![DetailBlock::Error(settings::plain(error))],
                },
            );
        } else {
            self.set_status("error");
            self.insert_entry(&Request::Prepare(params).failure(error));
        }
    }

    fn show_update_problem(&mut self, mut parent: UiPicker, note: &str, detail: DetailSheet) {
        parent.show_error_sheet(detail);
        self.input_ui.set_composer(ComposerMode::Picker(
            parent.with_overlay_notes(/*subtitle*/ None, Some(note.into())),
        ));
    }
}

fn review(
    params: ExtensionsPrepareParams,
    origin: ExtensionOrigin,
    preview: ExtensionReview,
    words: Words,
) -> UiPicker {
    let detail = review_details(&params.action, origin, &preview);
    let version = transition(
        preview.update.as_ref().map(|u| u.previous.version.as_str()),
        &preview.definition.version,
    );
    let name = preview
        .id
        .rsplit('/')
        .next()
        .unwrap_or(&preview.id)
        .escape_debug()
        .to_string();
    let action = words.action;
    let title = format!("{action} {name}?");
    let apply = Box::new(Apply {
        params: ExtensionsApplyParams::new(params, preview.revision),
        id: preview.id,
        name,
        words,
    });
    let items = [("Cancel", "cancel"), (action, "apply")]
        .into_iter()
        .map(|(label, value)| PickerItem {
            detail: Some(detail.clone().into()),
            ..PickerItem::new(label.into(), value.into())
        })
        .collect();
    pages::overlay("review", title, items, Page::Review(apply))
        .with_literal_filter()
        .with_overlay_notes(Some(format!("Version {version}")), /*footnote*/ None)
        .with_confirm_verb("choose")
}

fn review_details(
    action: &ExtensionAction,
    origin: ExtensionOrigin,
    preview: &ExtensionReview,
) -> DetailSheet {
    let definition = &preview.definition;
    let scope = match origin {
        ExtensionOrigin::User => ALL_PROJECTS,
        ExtensionOrigin::Project => ONLY_PROJECT,
        _ => "Not yet supported",
    };
    let field = |label, value: &str| {
        DetailField::new(label, value.escape_debug().to_string(), DetailTone::Normal)
    };
    let install = &preview.install;
    let mut fields = vec![field("Where", scope), field("Source", &install.source)];
    if let Some(path) = &install.path {
        fields.push(field("Path", path));
    }
    let update = preview.update.as_ref();
    if let Some(commit) = &install.commit {
        let previous = update.and_then(|u| u.previous_commit.as_deref());
        fields.push(DetailField::new(
            "Commit",
            transition(previous, commit),
            DetailTone::Normal,
        ));
    }
    if let Some(url) = update.and_then(|u| u.compare_url.as_deref()) {
        fields.push(field("Compare", url));
    }
    fields.push(field("Location", &preview.destination.to_string_lossy()));
    let mut blocks = Vec::new();
    if let Some(update) = update {
        let old = &update.previous;
        blocks.push(
            if old.guard != definition.guard
                || old.runs != definition.runs
                || old.writes != definition.writes
                || old.git_hosts != definition.git_hosts
            {
                DetailBlock::Warning("Permissions changed".into())
            } else {
                DetailBlock::Muted("Permissions unchanged".into())
            },
        );
        blocks.push(pages::permission_fields(
            definition,
            pages::Previous::Installed(old),
        ));
        if !definition.runs.is_empty() {
            blocks.push(DetailBlock::Warning(pages::warning(definition).into()));
        }
        if definition.guard {
            blocks.push(DetailBlock::Warning(
                rho_sessions::extensions::GUARD_SCOPE.into(),
            ));
        }
        blocks.push(DetailBlock::Paragraph(
            if update.enabled {
                "Stays on with these permissions."
            } else {
                "Stays off until you turn it on."
            }
            .into(),
        ));
        blocks.push(DetailBlock::Rule);
        blocks.push(DetailBlock::Paragraph(
            if update.script_changed {
                "Script changed."
            } else {
                "Only other files changed."
            }
            .into(),
        ));
        blocks.extend(pages::description(definition));
    } else {
        if let Some(description) = pages::description(definition) {
            blocks.push(description);
            blocks.push(DetailBlock::Paragraph(String::new()));
        }
        blocks.push(pages::permission_fields(definition, pages::Previous::None));
    }
    blocks.extend([DetailBlock::Rule, DetailBlock::Fields(fields)]);
    if update.is_none() {
        let note = match (action, &preview.settings_path) {
            (ExtensionAction::Remove { .. }, Some(path)) => format!(
                "Settings are kept at {}.",
                path.to_string_lossy().escape_debug()
            ),
            (ExtensionAction::Remove { .. }, None) => "Settings are kept.".into(),
            _ => "Stays off until you turn it on.".into(),
        };
        blocks.push(DetailBlock::Paragraph(String::new()));
        blocks.push(DetailBlock::Paragraph(note));
    }
    DetailSheet { blocks }
}

fn transition(previous: Option<&str>, current: &str) -> String {
    match previous {
        Some(old) if old != current => {
            format!("{} → {}", old.escape_debug(), current.escape_debug())
        }
        _ => current.escape_debug().to_string(),
    }
}
