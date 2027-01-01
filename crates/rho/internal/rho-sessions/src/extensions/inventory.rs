//! Only the user home can grant execution. A project's own files are never
//! evidence of approval, even if they include a copy of another home's grant.
use super::{grant::Grant, Definition, Source, Status};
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    User,
    Project,
}

pub struct Entry {
    pub id: String,
    pub(super) ambiguous: bool,
    pub path: PathBuf,
    pub install: Option<rho_protocol::ExtensionInstall>,
    pub(super) receipt: PathBuf,
    pub status: Status,
    pub definition: Option<Definition>,
    pub pending: Vec<String>,
    pub(super) settings_path: PathBuf,
    pub settings: Option<rho_protocol::ExtensionSettings>,
    pub(super) grant: PathBuf,
    pub(super) guard: Option<[u8; 32]>,
    pub(super) scope: Scope,
    pub(super) revision: Option<String>,
}

pub(super) const STALE: &str = "the extension changed while you were reviewing it; review it again";

pub fn inventory(cwd: &Path) -> Result<Vec<Entry>> {
    inspect(&rho_other_agents::paths::rho_dir()?, Some(cwd))
}

pub(super) fn inspect(home: &Path, cwd: Option<&Path>) -> Result<Vec<Entry>> {
    Roots::new(home, cwd)?.inspect()
}

pub fn set_enabled(entry: &Entry, enabled: bool) -> Result<()> {
    let _lock = crate::edit_lock::acquire_edit_lock(&entry.grant)?;
    if enabled {
        let reviewed = entry.revision.as_ref().context("invalid extension")?;
        let (digest, definition) = entry.read()?;
        ensure!(
            entry.revision_for(digest, entry.grant_bytes()?.as_deref()) == *reviewed,
            "{STALE}"
        );
        rho_atomic_file::write_bytes_atomically(
            &entry.grant,
            &serde_json::to_vec(&Grant::new(
                entry.id.split_once('/').unwrap().1,
                digest,
                definition,
            ))?,
        )?;
    } else if let Err(error) = fs::remove_file(&entry.grant) {
        if error.kind() != ErrorKind::NotFound {
            return Err(error.into());
        }
    }
    Ok(())
}

impl Entry {
    /// The shortest name that identifies this entry in the current inventory.
    pub fn name(&self) -> &str {
        if self.ambiguous {
            &self.id
        } else {
            self.id.split_once('/').map_or(&self.id, |(_, name)| name)
        }
    }

    fn review(&mut self) -> Result<()> {
        let (digest, definition) = self.read()?;
        self.install = super::install::recorded_source(&self.receipt, Some(digest));
        let grant = self.grant_bytes()?;
        if let Some(bytes) = &grant {
            self.status = Grant::status(self.scope, bytes, digest, &definition);
        }
        self.revision = Some(self.revision_for(digest, grant.as_deref()));
        self.definition = Some(definition);
        self.settings = super::settings::inspect(self);
        Ok(())
    }

    pub(super) fn current_revision(&self) -> Result<String> {
        let source = source(&self.path)?;
        Ok(self.revision_for(
            Sha256::digest(source.as_bytes()).into(),
            self.grant_bytes()?.as_deref(),
        ))
    }

    fn grant_bytes(&self) -> Result<Option<Vec<u8>>> {
        match fs::read(&self.grant) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    // Include both the resolved script and the scoped grant path: two user
    // links can point at the same script but carry different approvals.
    fn revision_for(&self, digest: [u8; 32], grant: Option<&[u8]>) -> String {
        let mut hash = Sha256::new();
        for part in [
            self.id.as_bytes(),
            self.path.as_os_str().as_encoded_bytes(),
            self.grant.as_os_str().as_encoded_bytes(),
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.update(digest);
        if let Some(bytes) = grant {
            hash.update(Sha256::digest(bytes));
        }
        hex::encode(hash.finalize())
    }

    fn read(&self) -> Result<([u8; 32], Definition)> {
        let source = source(&self.path)?;
        let digest = Sha256::digest(source.as_bytes()).into();
        Ok((digest, parse(&self.path, source)?.1))
    }
}

pub(super) fn source(path: &Path) -> Result<String> {
    read_text(path, "source")
}
pub(super) fn read_text(path: &Path, kind: &str) -> Result<String> {
    let limit = crate::starlark_limits::EngineLimits::default().max_heap_bytes;
    let mut source = String::new();
    rho_workflow::open_resolved_file(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut source)?;
    ensure!(
        source.len() <= limit,
        "extension {kind} exceeds {limit} bytes (at least {} bytes)",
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
        roots: Roots::new(home, Some(cwd))?,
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
            .filter(|entry| {
                entry.guard.is_some()
                    || matches!(entry.status, Status::Disabled) && entry.grant.is_file()
            })
            .map(|entry| {
                let source = previous
                    .remove(&entry.id)
                    .filter(|file| {
                        file.entry.path == entry.path
                            && file.entry.ambiguous == entry.ambiguous
                            && file.entry.guard == entry.guard
                            && file.entry.status == entry.status
                    })
                    .unwrap_or_else(|| Source::shared(entry));
                (source.entry.id.clone(), source)
            })
            .collect();
        Ok(previous.values().cloned().collect())
    }
}

impl Scope {
    pub(super) fn prefix(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

pub(super) struct Root {
    pub scope: Scope,
    pub dir: PathBuf,
    settings: PathBuf,
    receipts: PathBuf,
    grants: PathBuf,
}

impl Root {
    pub fn grant(&self, name: &str) -> PathBuf {
        let key = hex::encode(Sha256::digest(
            self.dir.join(name).as_os_str().as_encoded_bytes(),
        ));
        self.grants.join(key)
    }
    pub fn settings(&self, name: &str) -> PathBuf {
        self.settings.join(format!("{name}.toml"))
    }
    pub fn receipt(&self, name: &str) -> PathBuf {
        self.receipts.join(format!("{name}.json"))
    }
}

pub(super) struct Roots {
    locations: Vec<Root>,
    pub project: Option<PathBuf>,
}

impl Roots {
    pub(super) fn new(home: &Path, cwd: Option<&Path>) -> Result<Self> {
        let home = match home.canonicalize() {
            Ok(home) => home,
            Err(error) if error.kind() == ErrorKind::NotFound => std::path::absolute(home)?,
            Err(error) => return Err(error.into()),
        };
        let root = |scope: Scope, dir: PathBuf, key: PathBuf| Root {
            scope,
            dir,
            settings: home.join("extension-settings").join(&key),
            receipts: home.join("extension-installs").join(key),
            grants: home.join("extension-grants").join(scope.prefix()),
        };
        let mut roots = vec![root(Scope::User, home.join("extensions"), "user".into())];
        let mut project_root = None;
        if let Some(project) = cwd
            .and_then(known_project_root)
            .and_then(|p| p.canonicalize().ok())
        {
            let dir = project.join(".rho/extensions");
            if dir != roots[0].dir {
                let key = hex::encode(Sha256::digest(project.as_os_str().as_encoded_bytes()));
                roots.push(root(Scope::Project, dir, Path::new("project").join(key)));
                project_root = Some(project);
            }
        }
        Ok(Self {
            locations: roots,
            project: project_root,
        })
    }

    pub(super) fn for_scope(&self, scope: Scope) -> Result<&Root> {
        self.locations
            .iter()
            .find(|r| r.scope == scope)
            .context("no project extension directory for this workspace")
    }

    pub(super) fn inspect(&self) -> Result<Vec<Entry>> {
        let mut entries = self.candidates()?;
        for entry in &mut entries {
            if matches!(entry.status, Status::Disabled) {
                if let Err(error) = entry.review() {
                    entry.status = Status::Invalid(error.to_string());
                }
            }
            if matches!(entry.status, Status::Invalid(_)) {
                entry.install =
                    super::install::recorded_source(&entry.receipt, /*digest*/ None);
            }
        }
        Ok(entries)
    }

    fn candidates(&self) -> Result<Vec<Entry>> {
        let mut entries = BTreeMap::<String, Entry>::new();
        for location in &self.locations {
            let root = &location.dir;
            let scope = location.scope;
            let files = |dir: &Path| match fs::read_dir(dir) {
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
                result => result.map(Some),
            };
            for file in files(root)?.into_iter().flatten() {
                let file = file?;
                let path = file.path();
                let kind = file.file_type()?;
                let single = path.extension().is_some_and(|e| e == "star");
                let link = kind.is_symlink();
                let backup = if kind.is_dir() {
                    super::install::interrupted_backup(&path)
                } else {
                    None
                };
                let interrupted = backup.is_some();
                let (name, script, folder) = if let Some(previous) = backup {
                    (path.file_name(), previous, false)
                } else if kind.is_dir() || (link && path.is_dir()) {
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
                let (script, status) = if interrupted {
                    let reason = format!(
                        "update interrupted; the previous copy is at {}",
                        script.to_string_lossy().escape_debug()
                    );
                    (script, Status::Interrupted(reason))
                } else {
                    match scope {
                        Scope::Project if link || script.is_symlink() => {
                            let reason = "project extensions cannot be symlinks; use a copy or put the symlink in ~/.rho/extensions";
                            (script, Status::Invalid(reason.to_owned()))
                        }
                        Scope::Project => (script, Status::Disabled),
                        Scope::User => match script.canonicalize() {
                            Ok(resolved) => (resolved, Status::Disabled),
                            Err(error) => (
                                script,
                                Status::Invalid(format!(
                                    "could not resolve symlink target: {error}"
                                )),
                            ),
                        },
                    }
                };
                let pending = if folder && matches!(status, Status::Disabled) {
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
                let grant = location.grant(name);
                // The user directory is scanned before the project directory.
                let user = match scope {
                    Scope::User => None,
                    Scope::Project => entries.get_mut(&format!("user/{name}")),
                };
                let ambiguous = user.is_some();
                if let Some(user) = user {
                    user.ambiguous = true;
                }
                let entry = Entry {
                    id: id.clone(),
                    ambiguous,
                    path: script,
                    status,
                    definition: None,
                    pending,
                    settings_path: location.settings(name),
                    receipt: location.receipt(name),
                    install: None,
                    settings: None,
                    grant,
                    guard: None,
                    scope,
                    revision: None,
                };
                entries
                    .entry(id)
                    .and_modify(|other: &mut Entry| {
                        other.status =
                            Status::Invalid("both a file and a folder define this extension".into())
                    })
                    .or_insert(entry);
            }
            // A missing or invalid script must not silently remove a guard.
            for file in files(&location.grants)?.into_iter().flatten() {
                let file = file?;
                if file.file_name().as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                let path = file.path();
                let Ok(Grant {
                    guard: Some(name),
                    digest,
                    ..
                }) = serde_json::from_slice(&fs::read(&path)?)
                else {
                    continue;
                };
                if location.grant(&name) != path {
                    continue;
                }
                let id = format!("{}/{name}", scope.prefix());
                let entry = entries.entry(id.clone()).or_insert_with(|| Entry {
                    id,
                    ambiguous: true,
                    path: root.join(&name),
                    status: Status::Invalid("guard file is missing".into()),
                    definition: None,
                    pending: Vec::new(),
                    settings_path: location.settings(&name),
                    receipt: location.receipt(&name),
                    install: None,
                    settings: None,
                    grant: path,
                    guard: None,
                    scope,
                    revision: None,
                });
                entry.guard = Some(digest);
            }
        }
        Ok(entries.into_values().collect())
    }
}
