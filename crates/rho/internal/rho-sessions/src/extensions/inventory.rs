//! Only the user home can grant execution. A project's own files are never
//! evidence of approval, even if they include a copy of another home's grant.
use super::{Definition, Source};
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
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Disabled,
    Enabled,
    Changed,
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
        if entry.grant.is_file() {
            entry.status = Status::Changed;
        }
        match entry.read() {
            Ok((digest, definition)) => {
                if entry.approved(&digest, &definition)? {
                    entry.status = Status::Enabled;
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
            &entry.permissions(&digest, &definition)?,
        )?;
    } else if let Err(error) = fs::remove_file(&entry.grant) {
        if error.kind() != ErrorKind::NotFound {
            return Err(error.into());
        }
    }
    Ok(())
}

impl Entry {
    fn permissions(&self, digest: &[u8; 32], definition: &Definition) -> Result<Vec<u8>> {
        Ok(match self.scope {
            Scope::Project => digest.to_vec(),
            Scope::User => {
                serde_json::to_vec(&(&definition.api, &definition.runs, &definition.writes))?
            }
        })
    }
    fn approved(&self, digest: &[u8; 32], definition: &Definition) -> Result<bool> {
        Ok(fs::read(&self.grant).ok().as_ref() == Some(&self.permissions(digest, definition)?))
    }
    pub(super) fn source(&self) -> Result<String> {
        let limit = crate::starlark_limits::EngineLimits::default().max_heap_bytes;
        let mut source = String::new();
        rho_workflow::open_resolved_file(&self.path)?
            .take(limit as u64 + 1)
            .read_to_string(&mut source)?;
        ensure!(
            source.len() <= limit,
            "extension source exceeds {limit} bytes (at least {} bytes)",
            source.len()
        );
        Ok(source)
    }
    fn parse(&self, source: String) -> Result<(AstModule, Definition)> {
        let ast = AstModule::parse(&self.path.to_string_lossy(), source, &Dialect::Standard)
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        let definition = Definition::read(&ast)?;
        Ok((ast, definition))
    }
    fn read(&self) -> Result<([u8; 32], Definition)> {
        let source = self.source()?;
        let digest = Sha256::digest(source.as_bytes()).into();
        Ok((digest, self.parse(source)?.1))
    }
    pub(super) fn approved_module(
        &self,
        source: String,
        digest: &[u8; 32],
    ) -> Result<Option<super::Loaded>> {
        let grant = fs::read(&self.grant)?;
        if matches!(self.scope, Scope::Project) && grant.as_slice() != digest {
            return Ok(None);
        }
        let (ast, definition) = self.parse(source)?;
        if grant != self.permissions(digest, &definition)? {
            return Ok(None);
        }
        super::Loaded::load(ast, definition).map(Some)
    }
}

pub(super) struct Active {
    roots: Roots,
    selection: Mutex<Option<Selection>>,
}

struct Selection {
    stamps: Vec<Option<SystemTime>>,
    files: Arc<[Arc<Source>]>,
}

pub(super) fn active(home: &Path, cwd: &Path) -> Result<Arc<Active>> {
    Ok(Arc::new(Active {
        roots: Roots::new(home, cwd)?,
        selection: Mutex::default(),
    }))
}

impl Active {
    /// A grant is atomically replaced on enable. Watch its directory as well
    /// as the install root so open sessions see new grants and package moves.
    pub fn current(&self) -> Result<Arc<[Arc<Source>]>> {
        let mut selection = self
            .selection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stamps = Vec::new();
        for (scope, dir) in &self.roots.dirs {
            let modified = dir.metadata().and_then(|m| m.modified()).ok();
            stamps.push(modified);
            if modified.is_some() {
                stamps.push(
                    self.roots
                        .grants
                        .join(scope.prefix())
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok(),
                );
            }
        }
        if let Some(previous) = selection
            .as_ref()
            .filter(|previous| previous.stamps == stamps)
        {
            return Ok(previous.files.clone());
        }
        let files: Arc<[_]> = self
            .roots
            .candidates()?
            .into_iter()
            .filter(|entry| entry.error.is_none() && entry.grant.is_file())
            .map(Source::shared)
            .collect();
        *selection = Some(Selection {
            stamps,
            files: files.clone(),
        });
        Ok(files)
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
