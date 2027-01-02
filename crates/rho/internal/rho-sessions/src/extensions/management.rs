//! The daemon and standalone terminal review the same inventory. The client's
//! revision identifies what was shown; an ID alone can only revoke a grant.
use super::{
    inventory::{self, Scope},
    set_enabled, Entry, Status,
};
use anyhow::{ensure, Context, Result};
use rho_protocol::{
    ExtensionDefinition, ExtensionEntry, ExtensionOrigin, ExtensionStatus, ExtensionTool,
    ExtensionToolAccess, ExtensionsListResponse, ExtensionsSetEnabledParams,
};
use rho_script::language::Access;
use std::path::Path;

fn inspect() -> Result<Vec<Entry>> {
    inventory::inspect(&rho_other_agents::paths::rho_dir()?)
}

fn find(id: &str) -> Result<Entry> {
    let mut entries = inspect()?.into_iter();
    entries
        .find(|entry| entry.id == id)
        .with_context(|| format!("unknown extension {id:?}"))
}

pub fn list() -> Result<ExtensionsListResponse> {
    let entries = inspect()?.into_iter().map(wire_entry).collect();
    Ok(ExtensionsListResponse::new(entries))
}

pub fn apply(params: ExtensionsSetEnabledParams) -> Result<ExtensionsListResponse> {
    let entry = find(&params.id)?;
    if params.enabled {
        ensure!(
            params.revision.is_some() && params.revision == entry.revision,
            "{}",
            inventory::STALE
        );
    }
    set_enabled(&entry, params.enabled)?;
    list()
}

pub fn set_setting(
    params: rho_protocol::ExtensionsSetSettingParams,
) -> Result<ExtensionsListResponse> {
    super::settings::save(&find(&params.id)?, params)?;
    list()
}

/// What a review shows of each tool.
pub(super) fn wire_tools(definition: &super::Definition) -> Vec<ExtensionTool> {
    let tools = definition.tools.iter().map(|tool| {
        let access = match tool.access {
            Access::Read => ExtensionToolAccess::Read,
            Access::Network => ExtensionToolAccess::Network,
            Access::Write => ExtensionToolAccess::Write,
        };
        ExtensionTool::new(tool.name.clone(), access)
    });
    tools.collect()
}

pub(super) fn wire_definition(d: super::Definition) -> ExtensionDefinition {
    let tools = wire_tools(&d);
    let mut definition =
        ExtensionDefinition::new(d.name, d.description, d.version, d.api, d.runs, d.writes);
    definition.guard = d.guard;
    definition.git_hosts = d.git_hosts;
    definition.env = d.env;
    definition.tools = tools;
    definition
}

fn wire_entry(entry: Entry) -> ExtensionEntry {
    let display_name = entry.title();
    let path = entry.location().map(Path::to_owned);
    let origin = match entry.scope {
        Scope::User => ExtensionOrigin::User,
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

/// The tools of an extension and what each can do, for both terminal reviews.
pub fn tool_list(tools: &[ExtensionTool]) -> String {
    if tools.is_empty() {
        return "none".into();
    }
    let tools = tools.iter().map(|tool| {
        let access = match tool.access {
            ExtensionToolAccess::Read => "read only",
            ExtensionToolAccess::Network => "read only, network",
            ExtensionToolAccess::Write => "can make changes",
            _ => "unknown access",
        };
        format!("{} ({access})", tool.name.escape_debug())
    });
    tools.collect::<Vec<_>>().join(", ")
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
