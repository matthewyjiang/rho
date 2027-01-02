//! Extensions that are part of Rho: on from the start, changed only by a
//! release. An `off` file in the home is all there is to turning one off. A
//! file of the person's own with the same name takes its place, on or off.
use super::{
    inventory::{Entry, Roots, Scope},
    Status,
};
use anyhow::Result;
use rho_pull_requests::script::host::{self, ScriptFile, ScriptOrigin};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// Each part of Rho that ships extensions, with their names and sources.
const SHIPPED: [&[(&str, &str)]; 1] = [&host::BUILT_IN];

pub(super) fn add(state: &Path, entries: &mut Vec<Entry>) {
    for (name, source) in SHIPPED.into_iter().flatten() {
        if entries
            .iter()
            .any(|entry| entry.id == format!("user/{name}"))
        {
            continue;
        }
        let mut ambiguous = false;
        for entry in entries.iter_mut() {
            if entry
                .id
                .split_once('/')
                .is_some_and(|(_, other)| other == *name)
            {
                entry.ambiguous = true;
                ambiguous = true;
            }
        }
        let state = state.join(name);
        entries.push(Entry {
            id: format!("{}/{name}", Scope::BuiltIn.prefix()),
            ambiguous,
            path: PathBuf::from(format!("{name}.star")),
            status: Status::Disabled,
            definition: None,
            pending: Vec::new(),
            settings_path: state.join("settings.toml"),
            receipt: state.join("install.json"),
            install: None,
            settings: None,
            grant: state.join("off"),
            text: Some((*source).to_owned()),
            guard: None,
            scope: Scope::BuiltIn,
            revision: None,
        });
    }
}

pub(super) fn turn_on(off: &Path) -> Result<()> {
    match fs::remove_file(off) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// The Git host scripts that are on, as they were approved.
pub fn host_scripts(home: &Path) -> Result<Vec<ScriptFile>> {
    let entries = Roots::new(home, /*cwd*/ None)?.inspect()?;
    Ok(entries
        .into_iter()
        .filter(|entry| entry.status == Status::Enabled)
        .filter(|entry| {
            let definition = entry.definition.as_ref();
            definition.is_some_and(|definition| !definition.git_hosts.is_empty())
        })
        .filter_map(|entry| {
            Some(ScriptFile {
                origin: match entry.scope {
                    Scope::BuiltIn => ScriptOrigin::BuiltIn,
                    Scope::User | Scope::Project => ScriptOrigin::Own,
                },
                name: entry.id,
                source: entry.text?,
            })
        })
        .collect())
}
