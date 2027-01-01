//! Only the user home can grant execution. A project's own files are never
//! evidence of approval, even if they include a copy of another home's grant.
use super::{grant::Grant, Definition, Review, Source};
use crate::workspace::known_project_root;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use starlark::syntax::{AstModule, Dialect};
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Disabled,
    Enabled,
    Changed,
    NeedsApproval,
}

#[derive(Clone, Copy)]
pub(super) enum Scope {
    User,
    Project,
}

pub struct Entry {
    pub id: String,
    pub path: PathBuf,
    pub status: Status,
    pub definition: Option<Definition>,
    pub review: Option<Review>,
    pub pending: Vec<String>,
    pub error: Option<String>,
    pub(super) grant: PathBuf,
    pub(super) scope: Scope,
    reviewed: Option<[u8; 32]>,
}

pub fn inventory(cwd: &Path) -> Result<Vec<Entry>> {
    inspect(&rho_other_agents::paths::rho_dir()?, cwd)
}

pub(super) fn inspect(home: &Path, cwd: &Path) -> Result<Vec<Entry>> {
    let mut entries = Roots::new(home, cwd)?.candidates()?;
    for entry in &mut entries {
        if entry.error.is_some() {
            continue;
        }
        let grant = fs::read(&entry.grant).ok();
        let approved = grant
            .as_deref()
            .and_then(|bytes| Grant::approved_digest(entry.scope, bytes));
        entry.status = match (&grant, approved) {
            (None, _) => Status::Disabled,
            (Some(_), None) => Status::NeedsApproval,
            (Some(_), Some(_)) => Status::Changed,
        };
        match entry.read() {
            Ok((digest, definition)) => {
                if let Some(bytes) = grant {
                    if approved == Some(digest) {
                        entry.status = Status::Enabled;
                    } else {
                        entry.review = Some(Grant::review(&bytes, &definition));
                    }
                }
                entry.reviewed = Some(digest);
                entry.definition = Some(definition);
            }
            Err(error) => entry.error = Some(error.to_string()),
        }
    }
    Ok(entries)
}

pub fn set_enabled(entry: &Entry, enabled: bool) -> Result<()> {
    if enabled {
        let reviewed = entry.reviewed.context("invalid extension")?;
        let (digest, definition) = entry.read()?;
        ensure!(
            digest == reviewed,
            "the extension changed while you were reviewing it; run the command again"
        );
        rho_atomic_file::write_bytes_atomically(
            &entry.grant,
            &serde_json::to_vec(&Grant::new(digest, definition))?,
        )?;
    } else if let Err(error) = fs::remove_file(&entry.grant) {
        if error.kind() != ErrorKind::NotFound {
            return Err(error.into());
        }
    }
    Ok(())
}

impl Entry {
    fn read(&self) -> Result<([u8; 32], Definition)> {
        let source = source(&self.path)?;
        let digest = Sha256::digest(source.as_bytes()).into();
        Ok((digest, parse(&self.path, source)?.1))
    }
}

pub(super) fn source(path: &Path) -> Result<String> {
    let limit = crate::starlark_limits::EngineLimits::default().max_heap_bytes;
    let mut source = String::new();
    rho_workflow::open_resolved_file(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut source)?;
    ensure!(
        source.len() <= limit,
        "extension source exceeds {limit} bytes (at least {} bytes)",
        source.len()
    );
    Ok(source)
}
pub(super) fn parse(path: &Path, source: String) -> Result<(AstModule, Definition)> {
    let ast = AstModule::parse(&path.to_string_lossy(), source, &Dialect::Standard)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let definition = Definition::read(&ast)?;
    Ok((ast, definition))
}

pub(super) struct Active {
    roots: Roots,
    selection: Mutex<BTreeMap<String, Arc<Source>>>,
}

pub(super) fn active(home: &Path, cwd: &Path) -> Result<Arc<Active>> {
    Ok(Arc::new(Active {
        roots: Roots::new(home, cwd)?,
        selection: Mutex::default(),
    }))
}

impl Active {
    /// Recheck membership on each command: folder contents and symlink targets
    /// can change without touching the install directory's timestamp.
    pub fn current(&self) -> Result<Vec<Arc<Source>>> {
        let entries = self.roots.candidates()?;
        let mut previous = self
            .selection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *previous = entries
            .into_iter()
            .filter(|entry| entry.error.is_none() && entry.grant.is_file())
            .map(|entry| {
                let source = previous
                    .remove(&entry.id)
                    .filter(|file| file.entry.path == entry.path)
                    .unwrap_or_else(|| Source::shared(entry));
                (source.entry.id.clone(), source)
            })
            .collect();
        Ok(previous.values().cloned().collect())
    }
}

impl Scope {
    fn prefix(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

struct Roots {
    dirs: Vec<(Scope, PathBuf)>,
    grants: PathBuf,
}

impl Roots {
    fn new(home: &Path, cwd: &Path) -> Result<Self> {
        let home = match home.canonicalize() {
            Ok(home) => home,
            Err(error) if error.kind() == ErrorKind::NotFound => std::path::absolute(home)?,
            Err(error) => return Err(error.into()),
        };
        let mut roots = vec![(Scope::User, home.join("extensions"))];
        if let Some(project) = known_project_root(cwd).and_then(|p| p.canonicalize().ok()) {
            let dir = project.join(".rho/extensions");
            if dir != roots[0].1 {
                roots.push((Scope::Project, dir));
            }
        }
        Ok(Self {
            dirs: roots,
            grants: home.join("extension-grants"),
        })
    }
    fn candidates(&self) -> Result<Vec<Entry>> {
        let mut entries = BTreeMap::new();
        for (scope, root) in &self.dirs {
            let scope = *scope;
            let files = match fs::read_dir(root) {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                result => result?,
            };
            for file in files {
                let file = file?;
                let path = file.path();
                let kind = file.file_type()?;
                let single = path.extension().is_some_and(|e| e == "star");
                let link = kind.is_symlink();
                let (name, script, folder) = if kind.is_dir() || (link && path.is_dir()) {
                    let script = path.join("extension.star");
                    if !script.is_symlink() && !script.is_file() {
                        continue;
                    }
                    (path.file_name(), script, true)
                } else if single && (link || kind.is_file()) {
                    (path.file_stem(), path.clone(), false)
                } else {
                    continue;
                };
                let (script, error) = match scope {
                    Scope::Project if link || script.is_symlink() => {
                        let reason = "project extensions cannot be symlinks; use a copy or put the symlink in ~/.rho/extensions";
                        (script, Some(reason.to_owned()))
                    }
                    Scope::Project => (script, None),
                    Scope::User => match script.canonicalize() {
                        Ok(resolved) => (resolved, None),
                        Err(error) => (
                            script,
                            Some(format!("could not resolve symlink target: {error}")),
                        ),
                    },
                };
                let pending = if folder && error.is_none() {
                    ["skills", "agents", "prompts"]
                        .into_iter()
                        .filter(|name| path.join(name).is_dir())
                        .map(str::to_owned)
                        .collect()
                } else {
                    Vec::new()
                };
                let Some(name) = name.and_then(|n| n.to_str()) else {
                    continue;
                };
                let prefix = scope.prefix();
                let id = format!("{prefix}/{name}");
                // Both layouts have the same ID. Disable must revoke either layout,
                // even when both are present and activation is refused.
                let key = hex::encode(Sha256::digest(
                    root.join(name).as_os_str().as_encoded_bytes(),
                ));
                let grant = self.grants.join(prefix).join(key);
                let entry = Entry {
                    id: id.clone(),
                    path: script,
                    status: Status::Disabled,
                    definition: None,
                    review: None,
                    pending,
                    error,
                    grant,
                    scope,
                    reviewed: None,
                };
                entries
                    .entry(id)
                    .and_modify(|other: &mut Entry| {
                        other.error = Some("both a file and a folder define this extension".into())
                    })
                    .or_insert(entry);
            }
        }
        Ok(entries.into_values().collect())
    }
}
