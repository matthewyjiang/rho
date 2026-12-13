//! An upload owner is the same workspace and session identity the store
//! leases. It exists independently of the lazy transcript and its layout.
use std::{
    io,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::layout::workspace_key;
use crate::daemon::UploadDir as Dir;

const ROOT: &str = "uploads";
const PART: &str = ".part-";

#[derive(Clone, PartialEq, Eq)]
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
        home.join(ROOT).join(&self.0)
    }

    pub(crate) fn directory(&self, home: &Path) -> io::Result<Dir> {
        let root = ensure(&Dir::home(home)?, ROOT)?;
        ensure(&root, &self.0)
    }

    pub(crate) fn discard(&self, home: &Path) -> io::Result<()> {
        let result: io::Result<_> = (|| {
            let root = Dir::home(home)?.open(ROOT)?;
            let owner = root.open(&self.0)?;
            Ok((root, owner))
        })();
        let (root, owner) = match result {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        };
        for name in owner.names()? {
            if batch(&name) || partial(&name) {
                remove(&owner, &name)?;
            }
        }
        drop(owner);
        root.rmdir(&self.0)
    }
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
    for key in owners(&root)? {
        let dir = root.open(&key)?;
        for name in dir.names()?.into_iter().filter(|name| partial(name)) {
            remove(&dir, &name)?;
        }
    }
    Ok(())
}

pub(crate) struct Staging {
    owner: Dir,
    name: String,
    files: Option<Dir>,
    published: bool,
}

impl Staging {
    pub(crate) fn create(owner: Dir, id: &str) -> io::Result<Self> {
        let name = format!("{PART}{id}");
        let files = owner.create(&name)?;
        Ok(Self {
            owner,
            name,
            files: Some(files),
            published: false,
        })
    }

    pub(crate) fn files(&self) -> &Dir {
        self.files.as_ref().expect("unpublished batch")
    }

    pub(crate) fn publish(mut self) -> io::Result<()> {
        self.files.take();
        self.owner.publish(&self.name, &self.name[PART.len()..])?;
        self.published = true;
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            self.files.take();
            if let Err(error) = remove(&self.owner, &self.name) {
                tracing::warn!(kind = ?error.kind(), "could not clean upload staging");
            }
        }
    }
}

fn owners(root: &Dir) -> io::Result<impl Iterator<Item = String>> {
    Ok(root.names()?.into_iter().filter(|key| {
        key.strip_prefix("session-")
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    }))
}

#[derive(Default)]
pub(crate) struct Usage {
    pub(crate) session: u64,
    pub(crate) total: u64,
}

impl Owner {
    /// Count published directories, not catalog rows. This also sees CLI
    /// deletion, including while the daemon had this session unloaded.
    pub(crate) fn usage(&self, home: &Path, charge: impl Fn(u64) -> u64) -> io::Result<Usage> {
        let root = Dir::home(home)?.open(ROOT)?;
        let mut usage = Usage::default();
        for key in owners(&root)? {
            let dir = root.open(&key)?;
            let mut bytes = 0u64;
            for name in dir.names()?.into_iter().filter(|name| batch(name)) {
                let files = dir.open(&name)?;
                bytes = bytes.saturating_add(charge(0));
                for file in files.names()? {
                    bytes = bytes.saturating_add(charge(files.file_size(&file)?));
                }
            }
            if key == self.0 {
                usage.session = bytes;
            }
            usage.total = usage.total.saturating_add(bytes);
        }
        Ok(usage)
    }
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
