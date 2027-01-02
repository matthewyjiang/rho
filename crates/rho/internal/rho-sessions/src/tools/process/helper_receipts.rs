//! Only v1 UUIDs in the owner's private directory are process receipts.
use super::Receipt;
use rho_sdk::SessionId;
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(super) struct Directory {
    path: PathBuf,
    #[cfg(target_os = "linux")]
    _pin: File,
}

/// Runs before the directory in this home is opened.
#[cfg(test)]
pub(super) static ON_OPEN: Mutex<Option<(PathBuf, OnOpen)>> = Mutex::new(None);

#[cfg(test)]
type OnOpen = std::sync::Arc<dyn Fn() + Send + Sync>;

impl Directory {
    pub(super) fn open(home: &Path) -> io::Result<Self> {
        #[cfg(test)]
        {
            let hook = ON_OPEN.lock().unwrap().clone();
            if let Some((_, hook)) = hook.filter(|(hooked, _)| hooked == home) {
                hook();
            }
        }
        let path = rho_other_agents::paths::state_path(home, "process-v1");
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&path)?;
        private(&file)?;
        #[cfg(target_os = "linux")]
        let path = {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
        };
        Ok(Self {
            path,
            #[cfg(target_os = "linux")]
            _pin: file,
        })
    }

    pub(super) fn socket(&self, id: &str) -> io::Result<PathBuf> {
        let uuid = Uuid::parse_str(id).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(self.path.join(uuid.simple().to_string()))
    }

    pub(super) fn read(&self, id: &str) -> io::Result<Receipt> {
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.socket(id)?.with_extension("json"))?;
        let meta = private(&file)?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let receipt: Receipt =
            serde_json::from_reader(file).map_err(|_| io::ErrorKind::InvalidData)?;
        if receipt.id != id || receipt.end.as_ref().is_some_and(|end| end.state.is_live()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(receipt)
    }
}

fn private(file: &File) -> io::Result<fs::Metadata> {
    let meta = file.metadata()?;
    if meta.uid() != rho_local_ipc::current_uid() || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(meta)
}

/// One scan under the daemon lock. A session reopens only its own receipts,
/// including results its previous load left for the next turn.
#[derive(Default)]
pub struct Inventory(Mutex<HashMap<SessionId, HashSet<String>>>);

impl Inventory {
    pub fn scan(home: &Path) -> io::Result<Self> {
        let dir = match Directory::open(home) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        let inventory = Self::default();
        for entry in fs::read_dir(&dir.path)? {
            let name = entry?.file_name();
            let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
                continue;
            };
            let Ok(id) = Uuid::parse_str(stem) else {
                continue;
            };
            if stem != id.simple().to_string() {
                continue;
            }
            match dir.read(&id.to_string()) {
                Ok(receipt) => match SessionId::from_string(receipt.session) {
                    Ok(session) => inventory.track(&session, &receipt.id),
                    Err(_) => {
                        tracing::warn!(target: "rho_coding_agent::tools::process::helper::receipts", %id, "invalid session in process receipt")
                    }
                },
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::tools::process::helper::receipts", %id, %error, "could not read process receipt")
                }
            }
        }
        Ok(inventory)
    }

    pub fn track(&self, session: &SessionId, id: &str) {
        self.0
            .lock()
            .unwrap()
            .entry(session.clone())
            .or_default()
            .insert(id.to_owned());
    }

    pub fn sessions(&self) -> Vec<SessionId> {
        self.0.lock().unwrap().keys().cloned().collect()
    }

    pub fn read(&self, home: &Path, session: &SessionId) -> io::Result<Vec<Receipt>> {
        let Some(ids) = self.0.lock().unwrap().get(session).cloned() else {
            return Ok(Vec::new());
        };
        let dir = Directory::open(home)?;
        Ok(ids
            .into_iter()
            .filter_map(|id| match dir.read(&id) {
                Ok(receipt) if receipt.session == session.as_str() => Some(receipt),
                Ok(_) => None,
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::tools::process::helper::receipts", %id, %error, "could not recover process receipt");
                    None
                }
            })
            .collect())
    }

    pub fn retire(&self, home: &Path, session: &SessionId, id: &str) -> io::Result<()> {
        let remove = || {
            let dir = Directory::open(home)?;
            if dir.read(id)?.session != session.as_str() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            fs::remove_file(dir.socket(id)?.with_extension("json"))
        };
        if let Err(error) = remove() {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error);
            }
        }
        let mut sessions = self.0.lock().unwrap();
        if let Some(ids) = sessions.get_mut(session) {
            ids.remove(id);
            if ids.is_empty() {
                sessions.remove(session);
            }
        }
        Ok(())
    }
}
