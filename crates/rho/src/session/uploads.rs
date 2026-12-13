//! An upload owner is the same workspace and session identity the store
//! leases. It exists independently of the lazy transcript and its layout.
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::layout::workspace_key;
use crate::daemon::UploadDir as Dir;

const ROOT: &str = "uploads";
const PART: &str = ".part-";

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Owner(String);

impl Owner {
    pub(crate) fn new(workspace: &Path, id: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(workspace_key(workspace));
        hash.update([0]);
        hash.update(id);
        Self(format!("session-{}", hex::encode(hash.finalize())))
    }

    pub(crate) fn path(&self, home: &Path) -> PathBuf {
        crate::paths::without_verbatim_prefix(home.to_owned())
            .join(ROOT)
            .join(&self.0)
    }

    pub(crate) fn directory(&self, home: &Path) -> io::Result<Dir> {
        let root = ensure(&Dir::home(home)?, ROOT)?;
        match root.file_size(&format!(".retired-{}", self.0)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => ensure(&root, &self.0),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    pub(crate) fn discard(&self, home: &Path) -> io::Result<()> {
        if let Some(retirement) = self.prepare(home, &Evidence::Discarded)? {
            retirement.commit()?;
        }
        Ok(())
    }

    fn prepare(&self, home: &Path, evidence: &Evidence) -> io::Result<Option<Retirement>> {
        // Locate an existing owner without following links or requiring
        // private permissions on an unrelated, pre-existing uploads folder.
        match Dir::home(&self.path(home)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => drop(other?),
        }
        let root = Dir::home(home)?.open(ROOT)?;
        drop(root.open(&self.0)?);
        let marker = format!(".retired-{}", self.0);
        // Under the same session lease, a new delete supersedes an interrupted one.
        match root.file_size(&marker) {
            Ok(_) => root.unlink(&marker)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let temp = format!(".retiring-{}", Uuid::new_v4());
        let file = root.file(&temp)?;
        let write = || -> io::Result<()> {
            serde_json::to_writer(&file, evidence)?;
            file.sync_all()?;
            drop(file);
            root.publish_file(&temp, &marker)
        };
        if let Err(error) = write() {
            let _ = root.unlink(&temp);
            return Err(error);
        }
        if let Err(error) = root.sync() {
            // Only a saved session still has a transcript to retry against.
            if matches!(evidence, Evidence::Deleting { .. }) {
                let _ = root.unlink(&marker);
            }
            return Err(error);
        }
        let workspace = match evidence {
            Evidence::Deleting { cwd, .. } => Some(super::layout::session_dir_in_root(
                &super::session_root_in(home),
                cwd,
            )),
            Evidence::Discarded => None,
        };
        Ok(Some(Retirement {
            workspace,
            root,
            key: self.0.clone(),
            marker,
        }))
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
    let Some(home) = session_root
        .parent()
        .filter(|home| super::session_root_in(home) == session_root)
    else {
        return Ok(None);
    };
    let prepare = || -> io::Result<_> {
        let home = crate::paths::canonicalize(home)?;
        match std::fs::symlink_metadata(home.join(ROOT)) {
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
        tracing::warn!(kind = ?error.kind(), "could not prepare session attachment deletion");
        anyhow::anyhow!("could not prepare session attachment deletion")
    })
}

pub(super) struct Retirement {
    workspace: Option<PathBuf>,
    root: Dir,
    key: String,
    marker: String,
}

impl Retirement {
    pub(super) fn cancel(self) -> io::Result<()> {
        self.root.unlink(&self.marker)
    }

    pub(super) fn commit(self) -> io::Result<()> {
        if let Some(workspace) = self.workspace {
            crate::daemon::sync_dir(&workspace)?;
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
    let workspace = super::layout::session_dir_in_root(&store, &cwd);
    if Owner::new(&cwd, &id).0 != key
        || !transcript
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        || super::layout::session_id_from_path(&transcript).as_deref() != Some(id.as_str())
        || !store.join(&transcript).starts_with(&workspace)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // A missing workspace or an inaccessible ancestor isn't evidence of deletion.
    if !std::fs::metadata(&workspace)?.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let _lease = super::lease::lock_existing(&store, &cwd, &id)?;
    match std::fs::symlink_metadata(store.join(transcript)) {
        Ok(_) => root.unlink(marker),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            crate::daemon::sync_dir(&workspace)?;
            retire(root, key, marker)
        }
        Err(error) => Err(error),
    }
}

fn retire(root: &Dir, key: &str, marker: &str) -> io::Result<()> {
    match root.open(key) {
        Ok(dir) => {
            for name in dir.names()? {
                if batch(&name) || partial(&name) {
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
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => parent.open(name),
        result => result,
    }
}

fn batch(name: &str) -> bool {
    Uuid::try_parse(name).is_ok_and(|id| id.to_string() == name)
}

fn partial(name: &str) -> bool {
    name.strip_prefix(PART).is_some_and(batch)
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
pub(crate) fn reconcile(home: &Path) -> io::Result<()> {
    let root = match Dir::home(home)?.open(ROOT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let mut result = Ok(());
    for marker in root.names()? {
        if let Some(key) = marker.strip_prefix(".retired-").filter(|key| is_owner(key)) {
            let cleanup = recover(home, &root, key, &marker);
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

pub(crate) struct Staging {
    owner: Dir,
    name: String,
    files: Option<Dir>,
    finished: bool,
}

impl Staging {
    pub(crate) fn create(owner: Dir, id: &str) -> io::Result<Self> {
        let name = format!("{PART}{id}");
        let files = owner.create(&name)?;
        Ok(Self {
            owner,
            name,
            files: Some(files),
            finished: false,
        })
    }

    pub(crate) fn files(&self) -> &Dir {
        self.files.as_ref().expect("unpublished batch")
    }

    pub(crate) fn publish(&mut self) -> io::Result<()> {
        self.files.take();
        self.owner.publish(&self.name, &self.name[PART.len()..])?;
        self.finished = true;
        Ok(())
    }

    pub(crate) fn sync(&self) -> io::Result<()> {
        self.owner.sync()
    }

    pub(crate) fn rollback(&mut self) -> io::Result<()> {
        self.files.take();
        self.finished = true;
        remove(&self.owner, &self.name)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.finished {
            if let Err(error) = self.rollback() {
                tracing::warn!(kind = ?error.kind(), "could not clean upload staging");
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
pub(crate) struct Inventory(HashMap<Owner, u64>);

impl Inventory {
    pub(crate) fn refresh(&mut self, home: &Path, charge: impl Fn(u64) -> u64) -> io::Result<()> {
        let root = ensure(&Dir::home(home)?, ROOT)?;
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
                .filter(|name| batch(name) || partial(name))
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

    pub(crate) fn total(&self) -> u64 {
        self.0.values().copied().fold(0, u64::saturating_add)
    }

    pub(crate) fn bytes(&self, owner: &Owner) -> Option<u64> {
        self.0.get(owner).copied()
    }

    pub(crate) fn release(&mut self, owner: &Owner, bytes: u64) {
        *self.0.get_mut(owner).expect("registered upload owner") -= bytes;
    }

    pub(crate) fn record(&mut self, owner: Owner, bytes: u64) {
        *self.0.entry(owner).or_default() += bytes;
    }
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
