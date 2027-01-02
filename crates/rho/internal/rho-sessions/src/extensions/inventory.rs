//! Only the user home can grant execution. A project's own files are never
//! evidence of approval, even if they include a copy of another home's grant.
use super::{grant::Grant, Definition, Source, Status};
use crate::workspace::known_project_root;
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use starlark::syntax::AstModule;
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    User,
    Project,
    /// Ships with Rho. No folder holds one.
    BuiltIn,
}

pub struct Entry {
    pub id: String,
    pub(super) ambiguous: bool,
    /// Another one here goes by the name its file gives.
    pub(super) same_name: bool,
    pub path: PathBuf,
    pub install: Option<rho_protocol::ExtensionInstall>,
    pub(super) receipt: PathBuf,
    pub status: Status,
    pub definition: Option<Definition>,
    pub pending: Vec<String>,
    pub(super) settings_path: PathBuf,
    pub settings: Option<rho_protocol::ExtensionSettings>,
    /// What records the choice: an approval, or that a built-in one is off.
    pub(super) grant: PathBuf,
    /// The reviewed text, or a built-in one's own.
    pub(super) text: Option<String>,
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
    let mut approval = Vec::new();
    if enabled {
        let reviewed = entry.revision.as_ref().context("invalid extension")?;
        let (digest, definition, _) = entry.read()?;
        ensure!(
            entry.revision_for(digest, entry.choice()?.as_deref()) == *reviewed,
            "{STALE}"
        );
        let name = entry.id.split_once('/').unwrap().1;
        approval = serde_json::to_vec(&Grant::new(name, digest, definition))?;
    }
    // A file says that one of the person's own is on, or a built-in one off.
    if enabled != (entry.scope == Scope::BuiltIn) {
        rho_atomic_file::write_bytes_atomically(&entry.grant, &approval)?;
    } else if let Err(error) = fs::remove_file(&entry.grant) {
        if error.kind() != ErrorKind::NotFound {
            return Err(error.into());
        }
    }
    Ok(())
}

pub(super) fn grant_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(error) if error.kind() == ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        result => result.map(Some).with_context(|| path.display().to_string()),
    }
}

impl Entry {
    /// What people read: the name its file gives, with the ID where another
    /// one here is called that. Without a readable file, [`Self::name`].
    pub fn title(&self) -> String {
        match &self.definition {
            Some(definition) if self.same_name => format!("{} ({})", definition.name, self.id),
            Some(definition) => definition.name.clone(),
            None => self.name().to_owned(),
        }
    }

    /// The name of its file or folder, which commands take, with the scope
    /// if that is needed to identify it.
    pub fn name(&self) -> &str {
        if self.ambiguous {
            &self.id
        } else {
            self.id.split_once('/').map_or(&self.id, |(_, name)| name)
        }
    }

    /// The file, unless it's part of Rho.
    pub fn location(&self) -> Option<&Path> {
        (self.scope != Scope::BuiltIn).then_some(&self.path)
    }

    /// What was last chosen for it. A built-in one is off only if that is
    /// certain.
    fn choice(&self) -> Result<Option<Vec<u8>>> {
        match self.scope {
            Scope::BuiltIn => Ok(self.grant.exists().then(Vec::new)),
            Scope::User | Scope::Project => grant_bytes(&self.grant),
        }
    }

    fn review(&mut self) -> Result<()> {
        let (digest, definition, text) = self.read()?;
        ensure!(
            self.scope != Scope::Project || definition.git_hosts.is_empty(),
            "project extensions can't connect Git hosts; put it in ~/.rho/extensions"
        );
        self.install = super::install::recorded_source(&self.receipt, Some(digest));
        let grant = self.choice()?;
        if self.scope == Scope::BuiltIn {
            self.status = match grant {
                Some(_) => Status::Disabled,
                None => Status::Enabled,
            };
        } else if let Some(bytes) = &grant {
            self.status = Grant::status(self.scope, bytes, digest, &definition);
        }
        self.revision = Some(self.revision_for(digest, grant.as_deref()));
        self.definition = Some(definition);
        self.text = Some(text);
        self.settings = super::settings::inspect(self);
        Ok(())
    }

    pub(super) fn current_revision(&self) -> Result<String> {
        let source = self.source()?;
        Ok(self.revision_for(
            Sha256::digest(source.as_bytes()).into(),
            self.choice()?.as_deref(),
        ))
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

    fn source(&self) -> Result<String> {
        match self.scope {
            Scope::BuiltIn => self
                .text
                .clone()
                .context("a built-in extension has no text"),
            Scope::User | Scope::Project => source(&self.path),
        }
    }

    fn read(&self) -> Result<([u8; 32], Definition, String)> {
        let source = self.source()?;
        let digest = Sha256::digest(source.as_bytes()).into();
        let definition = parse(&self.path, source.clone())?.1;
        Ok((digest, definition, source))
    }
}

pub(super) fn source(path: &Path) -> Result<String> {
    read_text(path, "source")
}
pub(super) fn read_text(path: &Path, kind: &str) -> Result<String> {
    let limit = rho_script::EngineLimits::default().max_heap_bytes;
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
    let ast = rho_script::parse(&path.to_string_lossy(), source)?;
    let definition = Definition::read(&ast)?;
    Ok((ast, definition))
}

pub(super) struct Active {
    home: PathBuf,
    cwd: PathBuf,
    roots: OnceLock<Arc<Roots>>,
    selection: Mutex<BTreeMap<String, Arc<Source>>>,
}

impl Active {
    pub fn new(home: &Path, cwd: &Path) -> Arc<Self> {
        Arc::new(Self {
            home: home.to_owned(),
            cwd: cwd.to_owned(),
            roots: OnceLock::new(),
            selection: Mutex::default(),
        })
    }

    /// Recheck membership on each command: folder contents and symlink targets
    /// can change without touching the install directory's timestamp.
    pub fn current(&self) -> Result<Vec<Arc<Source>>> {
        // Pin only successful lookups so a repaired home works on the next command.
        let roots = match self.roots.get() {
            Some(roots) => roots,
            None => {
                let home = match self.home.canonicalize() {
                    Err(error)
                        if error.kind() == ErrorKind::NotFound && !self.home.is_symlink() =>
                    {
                        return Ok(Vec::new())
                    }
                    result => result.with_context(|| self.home.display().to_string())?,
                };
                self.roots
                    .get_or_init(|| Arc::new(Roots::at(home, Some(&self.cwd))))
            }
        };
        let entries = roots.candidates()?;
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
                    .unwrap_or_else(|| Source::shared(entry, roots.clone()));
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
            Self::BuiltIn => "built-in",
        }
    }
}

pub(super) struct Root {
    pub scope: Scope,
    pub dir: PathBuf,
    /// One folder per extension: approval, install record and settings.
    state: PathBuf,
    old_grants: PathBuf,
}

const APPROVAL: &str = "approval-";

impl Root {
    fn scripts(&self, files: fs::ReadDir, entries: &mut BTreeMap<String, Entry>) -> Result<()> {
        let scope = self.scope;
        for file in files {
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
                    Scope::User | Scope::BuiltIn => match script.canonicalize() {
                        Ok(resolved) => (resolved, Status::Disabled),
                        Err(error) => (
                            script,
                            Status::Invalid(format!("could not resolve symlink target: {error}")),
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
            // `...star` has the stem `..`, which would leave the state folder.
            let Some(name) = name
                .and_then(|n| n.to_str())
                .filter(|n| !matches!(*n, "." | ".."))
            else {
                continue;
            };
            let entry = Entry {
                pending,
                ..self.entry(name, script, status)
            };
            let id = entry.id.clone();
            entries
                .entry(id)
                .and_modify(|other: &mut Entry| {
                    other.status =
                        Status::Invalid("both a file and a folder define this extension".into())
                })
                .or_insert(entry);
        }
        Ok(())
    }

    pub(super) fn entry(&self, name: &str, path: PathBuf, status: Status) -> Entry {
        Entry {
            id: format!("{}/{name}", self.scope.prefix()),
            ambiguous: false,
            same_name: false,
            path,
            status,
            definition: None,
            pending: Vec::new(),
            settings_path: self.settings(name),
            receipt: self.receipt(name),
            install: None,
            settings: None,
            grant: self.grant(name),
            text: None,
            guard: None,
            scope: self.scope,
            revision: None,
        }
    }

    /// The file name binds the approval to the extension's full path.
    pub fn grant(&self, name: &str) -> PathBuf {
        let key = hex::encode(Sha256::digest(
            self.dir.join(name).as_os_str().as_encoded_bytes(),
        ));
        let grant = self.state.join(name).join(format!("{APPROVAL}{key}"));
        let old = self.old_grants.join(key);
        if old.exists() {
            if let Err(error) = self.carry_over(&old, &grant) {
                tracing::warn!(%error, path = %old.display(), "could not move extension approval");
            }
        }
        grant
    }

    /// Move an approval from where Rho 3.44 and 3.45 kept it. Every reader
    /// comes through `grant`, so a file there now is a later decision made in
    /// an older Rho and wins. Of two processes, one finds it already moved.
    fn carry_over(&self, old: &Path, grant: &Path) -> std::io::Result<()> {
        rho_atomic_file::create_private_dir(grant.parent().unwrap_or(&self.state))?;
        match fs::rename(old, grant) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            result => result?,
        }
        // The folders go once empty.
        let _ = fs::remove_file(crate::edit_lock::edit_lock_path(old));
        for dir in self.old_grants.ancestors().take(2) {
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }

    pub(super) fn state_of(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }
    pub fn settings(&self, name: &str) -> PathBuf {
        self.state_of(name).join("settings.toml")
    }
    pub fn receipt(&self, name: &str) -> PathBuf {
        self.state_of(name).join("install.json")
    }

    /// Every approval file, including those whose extension is gone.
    fn grants(&self) -> Result<Vec<PathBuf>> {
        let mut grants = Vec::new();
        for folder in list(&self.state)? {
            if folder.file_type()?.is_file() {
                continue;
            }
            grants.extend(
                list(&folder.path())?
                    .into_iter()
                    .filter(|file| {
                        file.file_name()
                            .as_encoded_bytes()
                            .starts_with(APPROVAL.as_bytes())
                    })
                    .map(|file| file.path()),
            );
        }
        Ok(grants)
    }
}

fn list(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir).and_then(Iterator::collect) {
        Err(error) if error.kind() == ErrorKind::NotFound && !dir.is_symlink() => Ok(Vec::new()),
        result => result.with_context(|| dir.display().to_string()),
    }
}

pub(super) struct Roots {
    built_in: Root,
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
        Ok(Self::at(home, cwd))
    }

    fn at(home: PathBuf, cwd: Option<&Path>) -> Self {
        let root = |scope: Scope, dir: PathBuf, key: PathBuf| Root {
            scope,
            dir,
            state: home.join("state/extensions").join(key),
            old_grants: home.join("extension-grants").join(scope.prefix()),
        };
        let mut roots = vec![root(Scope::User, home.join("extensions"), "user".into())];
        let mut project_root = None;
        if let Some(project) = cwd
            .and_then(known_project_root)
            .and_then(|p| p.canonicalize().ok())
        {
            let dir = project.join(".rho/extensions");
            if dir != roots[0].dir {
                let hash = hex::encode(Sha256::digest(project.as_os_str().as_encoded_bytes()));
                // Shortened, so that a long name still leaves room for the hash.
                let name = project.file_name().unwrap_or_default().to_string_lossy();
                let name: String = name.chars().take(32).collect();
                let key = format!("project/{name}-{}", &hash[..16]);
                roots.push(root(Scope::Project, dir, key.into()));
                project_root = Some(project);
            }
        }
        Self {
            built_in: root(Scope::BuiltIn, PathBuf::new(), "built-in".into()),
            locations: roots,
            project: project_root,
        }
    }

    pub(super) fn for_scope(&self, scope: Scope) -> Result<&Root> {
        self.locations
            .iter()
            .find(|r| r.scope == scope)
            .context("no project extension directory for this workspace")
    }

    pub(super) fn inspect(&self) -> Result<Vec<Entry>> {
        Ok(self.reviewed(self.candidates()?))
    }

    /// `entries` and the built-in ones, each read and held against what was
    /// chosen for it.
    pub(super) fn reviewed(&self, mut entries: Vec<Entry>) -> Vec<Entry> {
        super::built_in::add(&self.built_in, &mut entries);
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
        mark_same_names(&mut entries);
        one_extension_per_host(&mut entries);
        entries
    }

    /// The extensions whose files are there, by ID.
    pub(super) fn files(&self) -> BTreeMap<String, Entry> {
        let mut entries = BTreeMap::new();
        for location in &self.locations {
            let root = &location.dir;
            let scripts = match fs::read_dir(root) {
                Ok(files) => location.scripts(files, &mut entries),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.into()),
            };
            if let Err(error) = scripts {
                tracing::warn!(%error, path = %root.display(), "could not read extensions");
            }
        }
        entries
    }

    fn candidates(&self) -> Result<Vec<Entry>> {
        let mut entries = self.files();
        for location in &self.locations {
            let root = &location.dir;
            let scope = location.scope;
            // A missing or invalid script must not silently remove a guard.
            for path in location.grants()? {
                let Some(bytes) = grant_bytes(&path)? else {
                    continue;
                };
                let Ok(approved) = serde_json::from_slice::<Grant>(&bytes) else {
                    continue;
                };
                let Some(name) = approved.guard else { continue };
                // A copied folder is no approval. Its name can differ in case
                // where that doesn't matter, so compare the folders themselves:
                // the file can be replaced at any moment.
                let expected = location.grant(&name);
                let same_folder = expected
                    .parent()
                    .zip(path.parent())
                    .is_some_and(|(a, b)| same_file::is_same_file(a, b).unwrap_or(false));
                if !same_folder || expected.file_name() != path.file_name() {
                    continue;
                }
                let id = format!("{}/{name}", scope.prefix());
                let entry = entries.entry(id).or_insert_with(|| {
                    location.entry(&name, root.join(&name), Status::MissingGuard)
                });
                entry.guard = Some(approved.digest);
            }
        }
        let mut seen = BTreeMap::<&str, &mut bool>::new();
        for entry in entries.values_mut() {
            let name = entry.id.split_once('/').unwrap().1;
            if let Some(other) = seen.remove(name) {
                *other = true;
                entry.ambiguous = true;
            } else {
                seen.insert(name, &mut entry.ambiguous);
            }
        }
        Ok(entries.into_values().collect())
    }
}

/// A name is only what its author claims, so another's file name and ID count
/// too.
fn mark_same_names(entries: &mut [Entry]) {
    let names: Vec<_> = entries
        .iter()
        .map(|entry| {
            let declared = entry.definition.as_ref().map(|d| d.name.to_lowercase());
            (declared, entry.id.to_lowercase())
        })
        .collect();
    let file = |id: &str| id.split_once('/').map(|(_, name)| name.to_owned());
    for (index, entry) in entries.iter_mut().enumerate() {
        let (declared, id) = &names[index];
        let others = names.iter().enumerate().filter(|(at, _)| *at != index);
        entry.same_name = others.into_iter().any(|(_, (theirs, their_id))| {
            declared.as_ref().is_some_and(|name| {
                Some(name) == theirs.as_ref()
                    || Some(name) == file(their_id).as_ref()
                    || name.contains(their_id.as_str())
            }) || theirs.is_some() && *theirs == file(id)
        });
    }
}

/// The person's own extension that is on keeps its hosts: another that names
/// one can't be turned on. A built-in one only steps back for that host.
fn one_extension_per_host(entries: &mut [Entry]) {
    let mut taken = BTreeMap::<String, (String, String)>::new();
    for on in [true, false] {
        for entry in &mut *entries {
            if entry.scope != Scope::User || (entry.status == Status::Enabled) != on {
                continue;
            }
            let hosts = entry.definition.iter().flat_map(|d| &d.git_hosts);
            let other = hosts
                .clone()
                .find_map(|host| Some((host, taken.get(host).filter(|(id, _)| *id != entry.id)?)));
            if let Some((host, (_, name))) = other {
                entry.status = Status::Invalid(format!(
                    "{host} is already connected by {name}; turn it off first"
                ));
                entry.revision = None;
            } else if on {
                let owner = (entry.id.clone(), entry.title());
                taken.extend(hosts.map(|host| (host.clone(), owner.clone())));
            }
        }
    }
}
