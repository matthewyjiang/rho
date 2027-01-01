//! A grant belongs to the user, even when the script belongs to a project.
use super::{Definition, Source};
use crate::workspace::{known_project_root, ProjectTrust, ProjectTrusts};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use starlark::syntax::{AstModule, Dialect};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Entry {
    pub id: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub trusted: bool,
    pub definition: Option<Definition>,
    pub pending: Vec<String>,
    pub error: Option<String>,
    grant: PathBuf,
}

pub fn inventory(cwd: &Path) -> Result<Vec<Entry>> {
    let home = rho_other_agents::paths::rho_dir()?;
    let mut entries = candidates(
        &home,
        cwd,
        ProjectTrusts::of_this_process().extensions,
        true,
    )?;
    for entry in &mut entries {
        match parse(&entry.path).and_then(|ast| Definition::read(&ast)) {
            Ok(definition) => {
                entry.enabled = granted(&entry.grant, &definition);
                entry.definition = Some(definition);
            }
            Err(error) => entry.error = Some(error.to_string()),
        }
    }
    Ok(entries)
}

pub fn set_enabled(entry: &Entry, enabled: bool) -> Result<()> {
    if enabled {
        ensure!(entry.trusted, "project extensions are not trusted");
        let definition = entry.definition.as_ref().context("invalid extension")?;
        ensure!(
            &Definition::read(&parse(&entry.path)?)? == definition,
            "the extension changed; inspect it again"
        );
        rho_atomic_file::write_bytes_atomically(&entry.grant, &serde_json::to_vec(definition)?)?;
    } else if let Err(error) = fs::remove_file(&entry.grant) {
        if error.kind() != ErrorKind::NotFound {
            return Err(error.into());
        }
    }
    Ok(())
}

pub(super) fn granted(path: &Path, definition: &Definition) -> bool {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Definition>(&bytes).ok())
        .as_ref()
        == Some(definition)
}

pub(super) fn parse(path: &Path) -> Result<AstModule> {
    let source = rho_workflow::read_resolved_utf8(path)?;
    AstModule::parse(&path.to_string_lossy(), source, &Dialect::Standard)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

pub(super) fn active(home: &Path, cwd: &Path, trust: ProjectTrust) -> Result<Vec<Arc<Source>>> {
    Ok(candidates(home, cwd, trust, false)?
        .into_iter()
        .filter(|entry| entry.grant.is_file())
        .map(|entry| Source::shared(entry.path, entry.grant))
        .collect())
}

fn candidates(home: &Path, cwd: &Path, trust: ProjectTrust, inspect: bool) -> Result<Vec<Entry>> {
    let mut roots = vec![("user", home.join("extensions"), true)];
    if let Some(project) = (inspect || trust.is_trusted())
        .then(|| known_project_root(cwd))
        .flatten()
    {
        let dir = project.join(".rho/extensions");
        if dir != roots[0].1 {
            roots.push(("project", dir, trust.is_trusted()));
        }
    }
    let mut entries = BTreeMap::new();
    for (scope, root, trusted) in roots {
        let files = match fs::read_dir(root) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            result => result?,
        };
        for file in files {
            let file = file?;
            let path = file.path();
            let kind = file.file_type()?;
            let (name, script, pending) = if kind.is_dir() && path.join("extension.star").is_file()
            {
                let pending = ["skills", "agents", "prompts"]
                    .into_iter()
                    .filter(|name| path.join(name).is_dir())
                    .map(str::to_owned)
                    .collect();
                (path.file_name(), path.join("extension.star"), pending)
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "star") {
                (path.file_stem(), path.clone(), Vec::new())
            } else {
                continue;
            };
            let Some(name) = name.and_then(|name| name.to_str()) else {
                continue;
            };
            let id = format!("{scope}/{name}");
            let key = hex::encode(Sha256::digest(script.as_os_str().as_encoded_bytes()));
            let grant = home.join("extension-grants").join(key);
            let entry = Entry {
                id: id.clone(),
                path: script,
                enabled: false,
                trusted,
                definition: None,
                pending,
                error: None,
                grant,
            };
            ensure!(
                entries.insert(id.clone(), entry).is_none(),
                "both file and folder define {id}"
            );
        }
    }
    Ok(entries.into_values().collect())
}
