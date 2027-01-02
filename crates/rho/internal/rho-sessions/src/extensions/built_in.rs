//! Extensions that are part of Rho: on from the start, changed only by a
//! release. An `off` file in the home is all there is to turning one off. A
//! file of the person's own with the same name takes its place, on or off.
use super::{
    inventory::{self, Entry, Root, Roots, Scope},
    Status,
};
use anyhow::Result;
use rho_protocol::methods::ForgeSource;
use rho_pull_requests::script::host::{HostScript, ScriptFile, BUILT_IN};
use std::{path::Path, sync::Arc};

pub(super) fn add(root: &Root, entries: &mut Vec<Entry>) {
    for (name, source) in BUILT_IN {
        let named = |scope: Scope| format!("{}/{name}", scope.prefix());
        if entries.iter().any(|entry| entry.id == named(Scope::User)) {
            continue;
        }
        let project = entries
            .iter_mut()
            .find(|entry| entry.id == named(Scope::Project));
        let entry = Entry {
            ambiguous: project.is_some(),
            grant: root.state_of(name).join("off"),
            text: Some(source.to_owned()),
            ..root.entry(name, format!("{name}.star").into(), Status::Disabled)
        };
        if let Some(project) = project {
            project.ambiguous = true;
        }
        entries.push(entry);
    }
}

/// The Git host scripts that are on, as they were approved, the person's own
/// first. An approval that can't be read turns off only its own extension.
pub fn host_scripts(home: &Path) -> Result<Vec<ScriptFile>> {
    let roots = Roots::new(home, /*cwd*/ None)?;
    let entries = roots.reviewed(roots.files().into_values().collect());
    Ok(entries
        .into_iter()
        .filter(|entry| entry.status == Status::Enabled)
        .filter(|entry| {
            let definition = entry.definition.as_ref();
            definition.is_some_and(|definition| !definition.git_hosts.is_empty())
        })
        .filter_map(|entry| {
            Some(ScriptFile {
                from: match entry.scope {
                    Scope::BuiltIn => ForgeSource::BuiltIn,
                    Scope::User | Scope::Project => ForgeSource::Extension,
                },
                name: entry.id,
                source: entry.text?,
            })
        })
        .collect())
}

/// Each host the file at `path` connects, if it could be turned on.
pub fn host_script(path: &Path) -> Result<Vec<Arc<HostScript>>> {
    let path = path.canonicalize()?;
    let source = inventory::source(&path)?;
    inventory::parse(&path, source.clone())?;
    HostScript::read(&path.to_string_lossy(), &source)
}
