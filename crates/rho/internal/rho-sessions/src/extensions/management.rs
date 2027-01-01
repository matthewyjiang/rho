//! The daemon and standalone terminal review the same inventory. The client's
//! revision identifies what was shown; an ID alone can only revoke a grant.
use super::{
    inventory::{self, Scope},
    set_enabled, Entry, Status,
};
use anyhow::{ensure, Context, Result};
use rho_protocol::{
    ExtensionDefinition, ExtensionEntry, ExtensionOrigin, ExtensionStatus, ExtensionsListResponse,
    ExtensionsSetEnabledParams,
};
use std::path::Path;

fn entries(workspace: Option<&Path>) -> Result<Vec<Entry>> {
    let home = rho_other_agents::paths::rho_dir()?;
    if let Some(path) = workspace {
        ensure!(
            path.is_absolute(),
            "expected an absolute workspace directory"
        );
        if path.try_exists()? {
            ensure!(path.is_dir(), "expected an absolute workspace directory");
        } else {
            // A resumed session can outlive its worktree. Never resolve a
            // missing directory to a surviving ancestor's project.
            return inventory::inspect(&home, /*cwd*/ None);
        }
    }
    inventory::inspect(&home, workspace)
}

pub fn list(workspace: Option<&Path>) -> Result<ExtensionsListResponse> {
    Ok(ExtensionsListResponse::new(
        entries(workspace)?.into_iter().map(wire_entry).collect(),
    ))
}

pub fn apply(params: ExtensionsSetEnabledParams) -> Result<ExtensionsListResponse> {
    let workspace = params.workspace.as_deref();
    let entry = entries(workspace)?
        .into_iter()
        .find(|entry| entry.id == params.id)
        .with_context(|| format!("unknown extension {:?}", params.id))?;
    if params.enabled {
        ensure!(
            params.revision.is_some() && params.revision == entry.revision,
            "{}",
            inventory::STALE
        );
    }
    set_enabled(&entry, params.enabled)?;
    list(workspace)
}

pub fn set_setting(
    params: rho_protocol::ExtensionsSetSettingParams,
) -> Result<ExtensionsListResponse> {
    let workspace = params.workspace.clone();
    let entry = entries(workspace.as_deref())?
        .into_iter()
        .find(|entry| entry.id == params.id)
        .with_context(|| format!("unknown extension {:?}", params.id))?;
    super::settings::save(&entry, params)?;
    list(workspace.as_deref())
}

fn wire_entry(entry: Entry) -> ExtensionEntry {
    let display_name = entry.name().to_owned();
    let origin = match entry.scope {
        Scope::User => ExtensionOrigin::User,
        Scope::Project => ExtensionOrigin::Project,
    };
    let status = match entry.status {
        Status::Enabled => ExtensionStatus::Enabled,
        Status::Disabled => ExtensionStatus::Disabled,
        Status::NeedsApproval => ExtensionStatus::NeedsApproval,
        Status::Changed => ExtensionStatus::Changed,
        Status::CodeChanged => ExtensionStatus::CodeChanged,
        Status::Invalid(error) => ExtensionStatus::Invalid {
            error,
            has_grant: entry.grant.is_file(),
        },
        Status::PermissionsChanged { runs, writes } => {
            ExtensionStatus::PermissionsChanged { runs, writes }
        }
    };
    let definition = entry.definition.map(|d| {
        ExtensionDefinition::new(d.name, d.description, d.version, d.api, d.runs, d.writes)
    });
    let mut wire = ExtensionEntry::new(entry.id, display_name, origin, status);
    wire.path = Some(entry.path);
    wire.definition = definition;
    wire.pending = entry.pending;
    wire.settings = entry.settings;
    wire.revision = entry.revision;
    wire
}
