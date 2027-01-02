//! An upload owner is the same workspace and session identity the store
//! leases. It exists independently of the lazy transcript and its layout.
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::layout::workspace_key;
#[cfg(windows)]
mod security;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::Dir;
#[cfg(windows)]
pub use windows::Dir;

/// The Windows component rules apply to suggested names on every machine.
pub fn validate_component(name: &str) -> std::io::Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(*prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    });
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || device
        || name.chars().any(|c| c < ' ' || r#"\/:*?"<>|"#.contains(c))
        || name.encode_utf16().count() > 255
    {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

const ROOT: &str = "uploads";

/// The folder of `home` that holds [`ROOT`].
fn above_root(home: &Path) -> PathBuf {
    let root = rho_other_agents::paths::state_path(home, ROOT);
    root.parent().unwrap_or(home).to_owned()
}
const DISCARD_STAGE: &str = ".discarding-";
const PART: &str = ".part-";

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Owner(String);

impl Owner {
    pub fn new(workspace: &Path, id: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(workspace_key(workspace));
        hash.update([0]);
        hash.update(id);
        Self(format!("session-{}", hex::encode(hash.finalize())))
    }

    pub fn path(&self, home: &Path) -> PathBuf {
        rho_other_agents::paths::without_verbatim_prefix(above_root(home))
            .join(ROOT)
            .join(&self.0)
    }

    pub fn exists(&self, home: &Path) -> bool {
        Dir::home(&self.path(home)).is_ok()
    }

    pub fn directory(&self, home: &Path) -> io::Result<Dir> {
        let root = ensure(&Dir::home(&above_root(home))?, ROOT)?;
        match root.file_size(&format!(".retired-{}", self.0)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => ensure(&root, &self.0),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn discard(&self, home: &Path) -> io::Result<()> {
        if let Some(retirement) = self.prepare(home, &Evidence::Discarded)? {
            retirement.commit()?;
        }
        Ok(())
    }

    pub fn stage_discard(&self, home: &Path) -> io::Result<Option<Retirement>> {
        self.stage(home, &Evidence::Discarded)
    }

    fn prepare(&self, home: &Path, evidence: &Evidence) -> io::Result<Option<Retirement>> {
        let mut staged = self.stage(home, evidence)?;
        if let Some(retirement) = &mut staged {
            retirement.publish()?;
        }
        Ok(staged)
    }

    fn stage(&self, home: &Path, evidence: &Evidence) -> io::Result<Option<Retirement>> {
        // Locate an existing owner without following links or requiring
        // private permissions on an unrelated, pre-existing uploads folder.
        match Dir::home(&self.path(home)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => drop(other?),
        }
        let root = Dir::home(&above_root(home))?.open(ROOT)?;
        drop(root.open(&self.0)?);
        let marker = format!(".retired-{}", self.0);
        // Under the same session lease, a new delete supersedes an interrupted one.
        match root.file_size(&marker) {
            Ok(_) if matches!(evidence, Evidence::Deleting { .. }) => root.unlink(&marker)?,
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let (prefix, deletion) = match evidence {
            Evidence::Deleting {
                cwd, transcript, ..
            } => (".retiring-", Some(Deletion::new(home, cwd, transcript))),
            Evidence::Discarded => (DISCARD_STAGE, None),
        };
        let temp = format!("{prefix}{}", Uuid::new_v4());
        let file = root.file(&temp)?;
        let staged = Retirement {
            deletion,
            root: Arc::new(root),
            key: self.0.clone(),
            marker,
            temp: Some(temp),
        };
        let result = serde_json::to_writer(&file, evidence)
            .map_err(io::Error::from)
            .and_then(|()| file.sync_all());
        drop(file);
        result?;
        Ok(Some(staged))
    }
}

/// A durable delete intent identifies a specific transcript. Recovery checks
/// that exact path under the same lease, never the job list or catalog.
#[derive(serde::Serialize, serde::Deserialize)]
enum Evidence {
    Discarded,
    Deleting {
        cwd: PathBuf,
        id: String,
        transcript: PathBuf,
    },
}

pub(super) fn prepare_delete(
    session_root: &Path,
    resolved: &super::persistence::ResolvedSession,
) -> anyhow::Result<Option<Retirement>> {
    let Some(home) = rho_other_agents::paths::home_of(session_root)
        .filter(|home| super::session_root_in(home) == session_root)
    else {
        return Ok(None);
    };
    let prepare = || -> io::Result<_> {
        let home = rho_other_agents::paths::canonicalize(home)?;
        match std::fs::symlink_metadata(above_root(&home).join(ROOT)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(_) => (),
            Err(error) => return Err(error),
        }
        let transcript = resolved
            .path
            .strip_prefix(session_root)
            .map_err(|_| io::ErrorKind::InvalidInput)?
            .to_owned();
        let evidence = Evidence::Deleting {
            cwd: resolved.cwd.clone(),
            id: resolved.id.clone(),
            transcript,
        };
        Owner::new(&resolved.cwd, &resolved.id).prepare(&home, &evidence)
    };
    prepare().map_err(|error| {
        tracing::warn!(target: "rho_coding_agent::session::uploads", kind = ?error.kind(), "could not prepare session attachment deletion");
        anyhow::anyhow!("could not prepare session attachment deletion")
    })
}

struct Deletion {
    workspace: PathBuf,
    transcript: PathBuf,
}

impl Deletion {
    fn new(home: &Path, cwd: &Path, transcript: &Path) -> Self {
        let store = super::session_root_in(home);
        Self {
            workspace: super::layout::session_dir_in_root(&store, cwd),
            transcript: store.join(transcript),
        }
    }

    fn sync(&self) -> io::Result<()> {
        let parent = self.transcript.parent().ok_or(io::ErrorKind::InvalidData)?;
        // A failed recursive removal may have unlinked only the transcript.
        if parent != self.workspace {
            match std::fs::symlink_metadata(parent) {
                Ok(meta) if meta.is_dir() => rho_atomic_file::sync_dir(parent)?,
                Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        }
        rho_atomic_file::sync_dir(&self.workspace)
    }
}

pub struct Retirement {
    // Temporary files never authorize retirement.
    temp: Option<String>,
    deletion: Option<Deletion>,
    root: Arc<Dir>,
    key: String,
    marker: String,
}

impl Drop for Retirement {
    fn drop(&mut self) {
        let Some(temp) = self.temp.take() else {
            return;
        };
        let root = Arc::clone(&self.root);
        let rollback = move || {
            let _ = root.unlink(&temp);
        };
        // A refused or cancelled delete can drop staged evidence on a
        // runtime worker. Never publish it, even if cleanup is interrupted.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn_blocking(rollback);
            }
            Err(_) => rollback(),
        }
    }
}

impl Retirement {
    fn publish(&mut self) -> io::Result<()> {
        if let Some(temp) = &self.temp {
            self.root.publish_file(temp, &self.marker)?;
            self.temp = None;
        }
        if let Err(error) = self.root.sync() {
            if self.deletion.is_some() {
                let _ = self.root.unlink(&self.marker);
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn discard(&mut self) -> io::Result<()> {
        self.publish()?;
        if retire(&self.root, &self.key, &self.marker).is_err() {
            tracing::warn!(target: "rho_coding_agent::session::uploads", "marked session uploads await cleanup at startup");
        }
        Ok(())
    }

    pub(super) fn cancel(self) -> io::Result<()> {
        self.root.unlink(&self.marker)
    }

    pub(super) fn commit(self) -> io::Result<()> {
        if let Some(deletion) = &self.deletion {
            deletion.sync()?;
        }
        retire(&self.root, &self.key, &self.marker)
    }
}

fn recover(home: &Path, root: &Dir, key: &str, marker: &str) -> io::Result<()> {
    let evidence = serde_json::from_reader(root.reader(marker)?)?;
    let Evidence::Deleting {
        cwd,
        id,
        transcript,
    } = evidence
    else {
        return retire(root, key, marker);
    };
    let store = super::session_root_in(home);
    let deletion = Deletion::new(home, &cwd, &transcript);
    if Owner::new(&cwd, &id).0 != key
        || !transcript
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        || super::layout::session_id_from_path(&transcript).as_deref() != Some(id.as_str())
        || !deletion.transcript.starts_with(&deletion.workspace)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // A missing workspace or an inaccessible ancestor isn't evidence of deletion.
    if !std::fs::metadata(&deletion.workspace)?.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let _lease = super::lease::lock_existing(&store, &cwd, &id)?;
    match std::fs::symlink_metadata(&deletion.transcript) {
        Ok(_) => root.unlink(marker),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            deletion.sync()?;
            retire(root, key, marker)
        }
        Err(error) => Err(error),
    }
}

fn retire(root: &Dir, key: &str, marker: &str) -> io::Result<()> {
    match root.open(key) {
        Ok(dir) => {
            for name in dir.names()? {
                if uuid_name(&name) || partial(&name) {
                    remove(&dir, &name)?;
                }
            }
            drop(dir);
            root.rmdir(key)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    root.unlink(marker)
}

fn ensure(parent: &Dir, name: &str) -> io::Result<Dir> {
    match parent.create(name) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let child = parent.open(name)?;
            // A prior mkdir may have succeeded but failed to sync its parent.
            parent.sync()?;
            Ok(child)
        }
        result => result,
    }
}

fn uuid_name(name: &str) -> bool {
    Uuid::try_parse(name).is_ok_and(|id| id.to_string() == name)
}

fn partial(name: &str) -> bool {
    name.strip_prefix(PART).is_some_and(uuid_name)
}

fn remove(parent: &Dir, name: &str) -> io::Result<()> {
    let dir = parent.open(name)?;
    for file in dir.names()? {
        dir.file_size(&file)?;
        dir.unlink(&file)?;
    }
    drop(dir);
    parent.rmdir(name)
}

/// Only the exclusive daemon, before accepting connections. Absence from
/// a job list or the session index never establishes a discard.
pub fn reconcile(home: &Path) -> io::Result<()> {
    let root = match Dir::home(&above_root(home))?.open(ROOT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let mut result = Ok(());
    for marker in root.names()? {
        if let Some(key) = marker.strip_prefix(".retired-").filter(|key| is_owner(key)) {
            let cleanup = recover(home, &root, key, &marker);
            result = result.and(cleanup);
        } else if marker.strip_prefix(DISCARD_STAGE).is_some_and(uuid_name) {
            // Only this daemon stages discards. A standalone saved-session
            // delete can still be using its .retiring-* temporary file.
            let cleanup = root.file_size(&marker).and_then(|_| root.unlink(&marker));
            result = result.and(cleanup);
        }
    }
    for key in root.names()?.into_iter().filter(|name| is_owner(name)) {
        let cleanup = root.open(&key).and_then(|dir| {
            let mut cleaned = Ok(());
            for name in dir.names()?.into_iter().filter(|name| partial(name)) {
                cleaned = cleaned.and(remove(&dir, &name));
            }
            cleaned
        });
        result = result.and(cleanup);
    }
    result
}

pub struct Staging {
    owner: Dir,
    name: String,
    files: Option<Dir>,
    finished: bool,
}

impl Staging {
    pub fn create(owner: Dir, id: &str) -> io::Result<Self> {
        let name = format!("{PART}{id}");
        let files = owner.create(&name)?;
        Ok(Self {
            owner,
            name,
            files: Some(files),
            finished: false,
        })
    }

    pub fn files(&self) -> &Dir {
        self.files.as_ref().expect("unpublished batch")
    }

    pub fn publish(&mut self) -> io::Result<()> {
        self.files.take();
        self.owner.publish(&self.name, &self.name[PART.len()..])?;
        self.finished = true;
        Ok(())
    }

    pub fn sync(&self) -> io::Result<()> {
        self.owner.sync()
    }

    pub fn rollback(&mut self) -> io::Result<()> {
        self.files.take();
        self.finished = true;
        remove(&self.owner, &self.name)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.finished {
            if let Err(error) = self.rollback() {
                tracing::warn!(target: "rho_coding_agent::session::uploads", kind = ?error.kind(), "could not clean upload staging");
            }
        }
    }
}

fn is_owner(key: &str) -> bool {
    key.strip_prefix("session-")
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// One inventory per daemon. Only this daemon publishes; a CLI can
/// remove a whole owner but never adds a file. Refresh owner names on
/// admission without walking every previously accepted file again.
#[derive(Default)]
pub struct Inventory(HashMap<Owner, u64>);

impl Inventory {
    pub fn refresh(&mut self, home: &Path, charge: impl Fn(u64) -> u64) -> io::Result<()> {
        let root = ensure(&Dir::home(&above_root(home))?, ROOT)?;
        let owners: HashSet<_> = root
            .names()?
            .into_iter()
            .filter(|name| is_owner(name))
            .map(Owner)
            .collect();
        self.0.retain(|key, _| owners.contains(key));
        for owner in owners {
            if self.0.contains_key(&owner) {
                continue;
            }
            let dir = root.open(&owner.0)?;
            let mut bytes = charge(0);
            for name in dir
                .names()?
                .into_iter()
                .filter(|name| uuid_name(name) || partial(name))
            {
                let files = dir.open(&name)?;
                bytes = bytes.saturating_add(charge(0));
                for file in files.names()? {
                    bytes = bytes.saturating_add(charge(files.file_size(&file)?));
                }
            }
            self.0.insert(owner, bytes);
        }
        Ok(())
    }

    pub fn total(&self) -> u64 {
        self.0.values().copied().fold(0, u64::saturating_add)
    }

    pub fn bytes(&self, owner: &Owner) -> Option<u64> {
        self.0.get(owner).copied()
    }

    pub fn release(&mut self, owner: &Owner, bytes: u64) {
        *self.0.get_mut(owner).expect("registered upload owner") -= bytes;
    }

    pub fn record(&mut self, owner: Owner, bytes: u64) {
        *self.0.entry(owner).or_default() += bytes;
    }
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
