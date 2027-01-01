//! A source is resolved by the daemon. Only the review page holds an apply
//! request, bound to both the exact query and the revision the user saw.

use std::path::PathBuf;

use rho_protocol::{
    ExtensionAction, ExtensionOrigin, ExtensionReview, ExtensionsApplyParams,
    ExtensionsPrepareParams, ExtensionsPrepareResponse,
};

use super::{pages, Edit, Page, Request};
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
}

impl Apply {
    pub(super) fn adding(&self) -> bool {
        matches!(self.params.request.action, ExtensionAction::Add { .. })
    }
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
        response: ExtensionsPrepareResponse,
    ) {
        self.pop_picker_level();
        let ComposerMode::Picker(parent) = self.input_ui.composer() else {
            return;
        };
        let page = match response {
            ExtensionsPrepareResponse::Select { names } => {
                let items = names
                    .into_iter()
                    .map(|name| PickerItem::new(name.escape_debug().to_string(), name))
                    .collect();
                UiPicker::extensions("Choose extension", items, Page::Packages(params))
                    .with_confirm_verb("review")
            }
            ExtensionsPrepareResponse::Review { preview } => {
                let origin = match (&params.action, parent.extension_page()) {
                    (ExtensionAction::Add { origin, .. }, _) => *origin,
                    (ExtensionAction::Remove { .. }, Some(Page::Manage(selected))) => {
                        selected.entry.origin
                    }
                    _ => return,
                };
                review(params, origin, *preview)
            }
            _ => {
                self.input_ui.set_composer(ComposerMode::Input);
                self.set_status("error");
                self.insert_entry(&Request::Prepare(params).failure("Not yet supported"));
                return;
            }
        };
        self.open_child_picker(page);
    }
}

fn review(
    params: ExtensionsPrepareParams,
    origin: ExtensionOrigin,
    preview: ExtensionReview,
) -> UiPicker {
    let definition = preview.definition;
    let name = preview
        .id
        .rsplit('/')
        .next()
        .unwrap_or(&preview.id)
        .escape_debug()
        .to_string();
    let apply = Box::new(Apply {
        params: ExtensionsApplyParams::new(params, preview.revision),
        id: preview.id,
        name: name.clone(),
    });
    let (title, note) = if apply.adding() {
        (
            format!("Add {name}?"),
            "Stays off until you turn it on.".into(),
        )
    } else {
        let note = match preview.settings_path {
            Some(path) => format!(
                "Settings are kept at {}.",
                path.to_string_lossy().escape_debug()
            ),
            None => "Settings are kept.".into(),
        };
        (format!("Remove {name}?"), note)
    };
    let scope = match origin {
        ExtensionOrigin::User => ALL_PROJECTS,
        ExtensionOrigin::Project => ONLY_PROJECT,
        _ => "Not yet supported",
    };
    let field = |label, value: &str| {
        DetailField::new(label, value.escape_debug().to_string(), DetailTone::Normal)
    };
    let install = preview.install;
    let mut fields = vec![field("Where", scope), field("Source", &install.source)];
    if let Some(path) = &install.path {
        fields.push(field("Path", path));
    }
    if let Some(commit) = &install.commit {
        fields.push(field("Commit", commit));
    }
    fields.push(field("Location", &preview.destination.to_string_lossy()));
    let mut blocks = Vec::new();
    if let Some(description) = pages::description(&definition) {
        blocks.push(description);
        blocks.push(DetailBlock::Paragraph(String::new()));
    }
    blocks.extend([
        pages::permission_fields(&definition, /*status*/ None),
        DetailBlock::Rule,
        DetailBlock::Fields(fields),
        DetailBlock::Paragraph(String::new()),
        DetailBlock::Paragraph(note),
    ]);
    let detail = DetailSheet { blocks };
    let action = if apply.adding() { "Add" } else { "Remove" };
    let items = [("Cancel", "cancel"), (action, "apply")]
        .into_iter()
        .map(|(label, value)| PickerItem {
            detail: Some(detail.clone().into()),
            ..PickerItem::new(label.into(), value.into())
        })
        .collect();
    pages::overlay("review", title, items, Page::Review(apply))
        .with_literal_filter()
        .with_overlay_notes(
            Some(format!("Version {}", definition.version.escape_debug())),
            /*footnote*/ None,
        )
        .with_confirm_verb("choose")
}
