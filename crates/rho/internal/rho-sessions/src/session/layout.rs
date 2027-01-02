use anyhow::Context as _;
use std::{
    collections::HashSet,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use super::persistence::read_session_cwd;

/// Canonical transcript name inside a session folder.
pub(super) const SESSION_TRANSCRIPT_FILE_NAME: &str = "session.jsonl";
/// Sidecar directory name for web-access blobs inside a session folder.
pub(super) const SESSION_WEB_DIR_NAME: &str = "web";
/// Delegated run artifact directory inside a folder-layout session.
pub(super) const SESSION_SUBAGENTS_DIR_NAME: &str = "subagents";
/// Originals of tool results elided by compaction, inside a folder-layout session.
pub(super) const SESSION_RECALL_DIR_NAME: &str = "recall";
/// What the session's agent saw of each file, inside a folder-layout session.
pub(super) const SESSION_SEEN_FILES_NAME: &str = "seen-files.jsonl";
/// The artifacts of the agent an external runtime runs a session's turns
/// on: its status and attach journal (see `SessionEngine::AcpSession`).
pub(super) const SESSION_AGENT_DIR_NAME: &str = "agent";

/// One durable session unit on disk: folder layout or legacy flat transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SessionUnit {
    /// `<created-at>_<id>/session.jsonl` plus optional `web/` sidecar.
    Folder { dir: PathBuf },
    /// Legacy flat `<created-at>_<id>.jsonl` with optional `*.web/` companion.
    LegacyFile { path: PathBuf },
}

impl SessionUnit {
    /// Parses a workspace directory entry or an already-resolved transcript path.
    pub(super) fn from_path(path: &Path) -> Option<Self> {
        if path.is_dir() {
            let transcript = path.join(SESSION_TRANSCRIPT_FILE_NAME);
            return transcript.is_file().then(|| Self::Folder {
                dir: path.to_path_buf(),
            });
        }
        if is_folder_transcript(path) {
            return Some(Self::Folder {
                dir: path.parent()?.to_path_buf(),
            });
        }
        if is_legacy_transcript(path) {
            return Some(Self::LegacyFile {
                path: path.to_path_buf(),
            });
        }
        None
    }

    pub(super) fn transcript_path(&self) -> PathBuf {
        match self {
            Self::Folder { dir } => dir.join(SESSION_TRANSCRIPT_FILE_NAME),
            Self::LegacyFile { path } => path.clone(),
        }
    }

    /// Where the agent that runs the session's turns keeps its artifacts
    /// ([`SESSION_AGENT_DIR_NAME`]); `None` for a legacy flat transcript,
    /// which has no folder of its own to keep them in.
    pub(super) fn agent_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Folder { dir } => Some(dir.join(SESSION_AGENT_DIR_NAME)),
            Self::LegacyFile { .. } => None,
        }
    }

    pub(super) fn web_dir(&self) -> PathBuf {
        match self {
            Self::Folder { dir } => dir.join(SESSION_WEB_DIR_NAME),
            Self::LegacyFile { path } => {
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("session");
                path.parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(format!("{stem}.web"))
            }
        }
    }

    pub(super) fn subagents_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Folder { dir } => Some(dir.join(SESSION_SUBAGENTS_DIR_NAME)),
            Self::LegacyFile { .. } => None,
        }
    }

    pub(super) fn recall_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Folder { dir } => Some(dir.join(SESSION_RECALL_DIR_NAME)),
            Self::LegacyFile { .. } => None,
        }
    }

    pub(super) fn seen_files_log(&self) -> Option<PathBuf> {
        match self {
            Self::Folder { dir } => Some(dir.join(SESSION_SEEN_FILES_NAME)),
            Self::LegacyFile { .. } => None,
        }
    }

    pub(super) fn unit_name(&self) -> Option<&str> {
        match self {
            Self::Folder { dir } => dir.file_name()?.to_str(),
            Self::LegacyFile { path } => path.file_stem()?.to_str(),
        }
    }

    pub(super) fn id(&self) -> Option<String> {
        unit_id(self.unit_name()?).map(str::to_owned)
    }

    pub(super) fn created_at_from_name(&self) -> Option<u64> {
        self.unit_name()?
            .split_once('_')
            .and_then(|(timestamp, _)| parse_timestamp(timestamp))
    }

    /// Removes this session unit from disk (transcript, web sidecar, nested dirs).
    pub(super) fn delete_from_disk(&self) -> anyhow::Result<()> {
        match self {
            Self::Folder { dir } => {
                if dir.exists() {
                    fs::remove_dir_all(dir)?;
                }
            }
            Self::LegacyFile { path } => {
                let web_dir = self.web_dir();
                if path.exists() {
                    fs::remove_file(path)?;
                }
                if web_dir.exists() {
                    fs::remove_dir_all(&web_dir)?;
                }
            }
        }
        Ok(())
    }
}

/// Resolves a workspace entry or transcript path to the session JSONL file.
pub(super) fn resolve_transcript_path(path: &Path) -> Option<PathBuf> {
    SessionUnit::from_path(path).map(|unit| unit.transcript_path())
}

/// A folder name or the stem of a legacy transcript, without probing disk.
pub(super) fn unit_id(name: &str) -> Option<&str> {
    name.rsplit_once('_').map(|(_, id)| id)
}

/// The transcripts in workspace directory `dir` of the sessions whose id is
/// `wanted`, each with its id, whether or not it can be read. Fails when what
/// is there cannot be told.
pub(super) fn transcripts_in(
    dir: &Path,
    wanted: impl Fn(&str) -> bool,
) -> io::Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let legacy = is_legacy_transcript(&path);
        let name = if legacy {
            path.file_stem()
        } else {
            path.file_name()
        };
        // By name first, so only a wanted session's own trouble counts.
        let id = name.and_then(|name| name.to_str()).and_then(unit_id);
        let Some(id) = id.filter(|id| wanted(id)).map(str::to_owned) else {
            continue;
        };
        let transcript = if legacy {
            path
        } else {
            path.join(SESSION_TRANSCRIPT_FILE_NAME)
        };
        if transcript.try_exists()? {
            found.push((id, transcript));
        }
    }
    Ok(found)
}

pub(super) fn session_id_from_path(path: &Path) -> Option<String> {
    SessionUnit::from_path(path)?.id()
}

fn is_folder_transcript(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some(SESSION_TRANSCRIPT_FILE_NAME)
}

fn is_legacy_transcript(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.contains('_'))
        && !is_folder_transcript(path)
}

pub(super) fn session_root() -> anyhow::Result<PathBuf> {
    Ok(session_root_in(&rho_other_agents::paths::rho_dir()?))
}

/// Where the Rho home `rho_home` keeps its sessions.
pub fn session_root_in(rho_home: &Path) -> PathBuf {
    rho_other_agents::paths::state_path(rho_home, "sessions")
}

/// The ids of the sessions with a transcript under `session_root`, one that
/// cannot be read too. Fails when a folder cannot be listed, or when there
/// is no workspace folder, which a delete leaves: a home that is away, as
/// one not mounted, is no evidence that its sessions are gone.
pub(super) fn ids_on_disk(session_root: &Path) -> anyhow::Result<HashSet<String>> {
    let transcripts = transcripts_on_disk(session_root)?;
    Ok(transcripts.into_iter().map(|one| one.id).collect())
}

/// The id and workspace of each session under `session_root` whose transcript
/// changed at `since` or later, in Unix seconds. Fails as [`ids_on_disk`]
/// does, and when it can't tell that of one, so that none is left out.
pub(super) fn changed_since(
    session_root: &Path,
    since: u64,
) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut changed = Vec::new();
    for Transcript { id, path, found } in transcripts_on_disk(session_root)? {
        let at = found
            .and_then(|found| found.modified())
            .with_context(|| format!("could not look at {}", path.display()))?;
        let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
        if at.as_secs() >= since {
            let workspace = read_session_cwd(&path)
                .with_context(|| format!("could not read {}", path.display()))?;
            changed.push((id, workspace));
        }
    }
    Ok(changed)
}

/// A session's transcript, and what looking at it found.
struct Transcript {
    id: String,
    path: PathBuf,
    found: std::io::Result<fs::Metadata>,
}

/// Every transcript under `session_root`, as [`ids_on_disk`] says.
fn transcripts_on_disk(session_root: &Path) -> anyhow::Result<Vec<Transcript>> {
    let list = |folder: &Path| {
        fs::read_dir(folder).with_context(|| format!("could not list {}", folder.display()))
    };
    let mut transcripts = Vec::new();
    let mut workspaces = 0;
    for entry in list(session_root)? {
        let entry = entry?;
        // The index's files, which come and go.
        if entry.file_type()?.is_file() {
            continue;
        }
        let workspace = entry.path();
        // Not `is_dir`, which says no of a folder it could not look at.
        let found = fs::metadata(&workspace)
            .with_context(|| format!("could not look at {}", workspace.display()))?;
        if !found.is_dir() {
            continue;
        }
        workspaces += 1;
        for unit in list(&workspace)? {
            let unit = unit?.path();
            let (transcript, name) = match is_legacy_transcript(&unit) {
                true => (unit.clone(), unit.file_stem()),
                false => (unit.join(SESSION_TRANSCRIPT_FILE_NAME), unit.file_name()),
            };
            // What a delete cut short leaves has no transcript.
            let found = fs::metadata(&transcript);
            let gone = found.as_ref().is_err_and(|error| {
                matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
            });
            let name = name.filter(|_| !gone).and_then(|name| name.to_str());
            if let Some(id) = name.and_then(unit_id) {
                transcripts.push(Transcript {
                    id: id.to_owned(),
                    path: transcript,
                    found,
                });
            }
        }
    }
    anyhow::ensure!(
        workspaces > 0,
        "{} has no workspace folder",
        session_root.display()
    );
    Ok(transcripts)
}

pub(super) fn session_dir_in_root(session_root: &Path, cwd: &Path) -> PathBuf {
    session_root.join(workspace_key(cwd))
}

pub(super) fn ensure_session_dir(session_root: &Path, cwd: &Path) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(session_root)?;
    set_private_dir_permissions(session_root)?;

    let dir = session_dir_in_root(session_root, cwd);
    fs::create_dir_all(&dir)?;
    set_private_dir_permissions(&dir)?;
    Ok(dir)
}

pub(super) fn set_private_dir_permissions(path: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        const PRIVATE: u32 = 0o700;
        if !has_mode(fs::metadata(path), PRIVATE) {
            fs::set_permissions(path, fs::Permissions::from_mode(PRIVATE))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

pub(super) fn set_private_file_permissions(file: &fs::File) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        const PRIVATE: u32 = 0o600;
        if !has_mode(file.metadata(), PRIVATE) {
            file.set_permissions(fs::Permissions::from_mode(PRIVATE))?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file;
    }
    Ok(())
}

/// Whether a mode need not be set. Setting one waits for the file system's
/// journal even when it changes nothing, and every list, lookup and save asks
/// for modes that are right already.
#[cfg(unix)]
fn has_mode(metadata: std::io::Result<fs::Metadata>, mode: u32) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.is_ok_and(|metadata| metadata.permissions().mode() & 0o7777 == mode)
}

pub(super) fn workspace_key(cwd: &Path) -> String {
    format!("{}-{:016x}", encode_cwd(cwd), stable_path_hash(cwd))
}

pub(super) fn encode_cwd(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect()
}

fn stable_path_hash(path: &Path) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;

    path.to_string_lossy()
        .as_bytes()
        .iter()
        .fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
        })
}

pub(super) fn parse_timestamp(timestamp: &str) -> Option<u64> {
    timestamp.parse().ok()
}

pub(super) fn timestamp() -> String {
    unix_timestamp_secs().to_string()
}

pub(super) fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
