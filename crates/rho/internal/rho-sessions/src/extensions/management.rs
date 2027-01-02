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

pub(super) fn workspace_dir(workspace: Option<&Path>) -> Result<Option<&Path>> {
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
            return Ok(None);
        }
    }
    Ok(workspace)
}

fn roots(workspace: Option<&Path>) -> Result<inventory::Roots> {
    inventory::Roots::new(
        &rho_other_agents::paths::rho_dir()?,
        workspace_dir(workspace)?,
    )
}

pub fn list(workspace: Option<&Path>) -> Result<ExtensionsListResponse> {
    let roots = roots(workspace)?;
    let mut response =
        ExtensionsListResponse::new(roots.inspect()?.into_iter().map(wire_entry).collect());
    response.project = roots.project;
    Ok(response)
}

pub fn apply(params: ExtensionsSetEnabledParams) -> Result<ExtensionsListResponse> {
    let workspace = params.workspace.as_deref();
    let entry = roots(workspace)?
        .inspect()?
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
    let entry = roots(workspace.as_deref())?
        .inspect()?
        .into_iter()
        .find(|entry| entry.id == params.id)
        .with_context(|| format!("unknown extension {:?}", params.id))?;
    super::settings::save(&entry, params)?;
    list(workspace.as_deref())
}

pub(super) fn wire_definition(d: super::Definition) -> ExtensionDefinition {
    let mut definition =
        ExtensionDefinition::new(d.name, d.description, d.version, d.api, d.runs, d.writes);
    definition.guard = d.guard;
    definition.git_hosts = d.git_hosts;
    definition.env = d.env;
    definition
}

fn wire_entry(entry: Entry) -> ExtensionEntry {
    let display_name = entry.title();
    let path = entry.location().map(Path::to_owned);
    let origin = match entry.scope {
        Scope::User => ExtensionOrigin::User,
        Scope::Project => ExtensionOrigin::Project,
        Scope::BuiltIn => ExtensionOrigin::BuiltIn,
    };
    let status = match entry.status {
        Status::Enabled => ExtensionStatus::Enabled,
        Status::Disabled => ExtensionStatus::Disabled,
        Status::NeedsApproval => ExtensionStatus::NeedsApproval,
        Status::Changed => ExtensionStatus::Changed,
        Status::CodeChanged => ExtensionStatus::CodeChanged,
        Status::MissingGuard => ExtensionStatus::Invalid {
            error: "guard file is missing".into(),
            has_grant: true,
        },
        Status::Invalid(error) | Status::Interrupted(error) => ExtensionStatus::Invalid {
            error,
            has_grant: entry.grant.is_file() && entry.scope != Scope::BuiltIn,
        },
        Status::PermissionsChanged { runs, writes } => {
            ExtensionStatus::PermissionsChanged { runs, writes }
        }
    };
    let definition = entry.definition.map(wire_definition);
    let mut wire = ExtensionEntry::new(entry.id, display_name, origin, status);
    wire.path = path;
    wire.definition = definition;
    wire.pending = entry.pending;
    wire.settings = entry.settings;
    wire.install = entry.install;
    wire.revision = entry.revision;
    wire
}

/// Show each permission unambiguously in both terminal reviews.
pub fn permission_list(values: &[String]) -> String {
    if values.is_empty() {
        return "nothing".into();
    }
    values
        .iter()
        .map(|value| {
            if value == "nothing" || value.contains([',', '(', ')']) || value.trim() != value {
                format!("{value:?}")
            } else {
                value.escape_debug().to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}
