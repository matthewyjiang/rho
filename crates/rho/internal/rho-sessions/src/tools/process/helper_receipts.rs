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

/// Where helpers keep their files in `home`.
pub(super) fn place(home: &Path) -> PathBuf {
    home.join("state/process-v1")
}

/// Where a Rho before 4.0 kept them. A helper can't be moved: it holds the
/// path until its process ends.
fn old_place(home: &Path) -> PathBuf {
    home.join("process-v1")
}

impl Directory {
    /// The directory that holds the receipt `id`, or the one it will be in.
    pub(super) fn of(home: &Path, id: &str) -> io::Result<Self> {
        match Self::open(home, &old_place(home)) {
            Ok(old) if old.socket(id)?.with_extension("json").exists() => Ok(old),
            _ => Self::open(home, &place(home)),
        }
    }

    #[cfg_attr(
        not(test),
        expect(unused_variables, reason = "a test's hook needs `home`")
    )]
    fn open(home: &Path, path: &Path) -> io::Result<Self> {
        #[cfg(test)]
        {
            let hook = ON_OPEN.lock().unwrap().clone();
            if let Some((_, hook)) = hook.filter(|(hooked, _)| hooked == home) {
                hook();
            }
        }
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        private(&file)?;
        #[cfg(not(target_os = "linux"))]
        let path = path.to_owned();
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
        let inventory = Self::default();
        match Directory::open(home, &place(home)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            dir => inventory.add(&dir?)?,
        }
        // Goes at the first start after the last process in it is done.
        let old = old_place(home);
        let _ = fs::remove_dir(&old);
        match Directory::open(home, &old).and_then(|dir| inventory.add(&dir)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                tracing::warn!(target: "rho_coding_agent::tools::process::helper::receipts", %error, "could not look for an older Rho's processes")
            }
            _ => {}
        }
        Ok(inventory)
    }

    fn add(&self, dir: &Directory) -> io::Result<()> {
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
                    Ok(session) => self.track(&session, &receipt.id),
                    Err(_) => {
                        tracing::warn!(target: "rho_coding_agent::tools::process::helper::receipts", %id, "invalid session in process receipt")
                    }
                },
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::tools::process::helper::receipts", %id, %error, "could not read process receipt")
                }
            }
        }
        Ok(())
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
        Ok(ids
            .into_iter()
            .filter_map(|id| match Directory::of(home, &id).and_then(|dir| dir.read(&id)) {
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
            let dir = Directory::of(home, id)?;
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
