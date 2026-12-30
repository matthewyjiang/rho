//! What a skill's folder holds, and its revision, by which a client says
//! what it read.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use rho_protocol::{ConfigRevision, SkillFile};
use sha2::{Digest, Sha256};

use super::super::text_file;
use rho_sessions::{paths::opens_another_entry, skills::SKILL_FILE};

/// A skill's folder as it was read.
///
/// Its revision has two halves: `SKILL.md`'s bytes, which an edit compares,
/// and everything else, which a delete compares too.
pub(super) struct Snapshot {
    /// The bytes of `SKILL.md`; `None` when it is missing, is not a file or
    /// could not be read.
    skill_file: Option<Vec<u8>>,
    /// Where the folder leads when it is a link, whose target the entries
    /// are then in.
    link: Option<PathBuf>,
    /// In path order.
    entries: Vec<Entry>,
}

/// Something below a skill's folder. Its `SKILL.md` is one only when it is a
/// link or its bytes could not be read.
struct Entry {
    /// From the skill's folder.
    path: PathBuf,
    kind: Kind,
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    File,
    /// Never followed; where it leads.
    Link(PathBuf),
    Folder,
    /// A folder whose files rho cannot list, or what has a name that opens
    /// something else.
    Unreadable,
    /// A folder another file system is mounted on; never entered.
    Mount,
}

impl Snapshot {
    /// The user's skill in the folder `dir`, whole. A link is not entered,
    /// since only it is the user's to delete here.
    pub(super) fn of_own(dir: &Path) -> io::Result<Self> {
        let link = link_target(dir)?;
        let entries = match link {
            Some(_) => Vec::new(),
            None => walk(dir, usize::MAX)?,
        };
        Ok(Self::new(dir, link, entries))
    }

    /// The skill in the folder `dir` or where that leads, to be shown. Fails
    /// once its files' names alone are over what an answer holds, since any
    /// project may link to a folder as large as `/`.
    pub(super) fn to_show(dir: &Path) -> io::Result<Self> {
        let link = link_target(dir)?;
        let entries = match (&link, walk(dir, text_file::ANSWER_LIMIT)) {
            (_, Ok(entries)) => entries,
            // A link is one whatever becomes of its target.
            (Some(_), Err(error)) if error.kind() != io::ErrorKind::FileTooLarge => Vec::new(),
            (_, Err(error)) => return Err(error),
        };
        Ok(Self::new(dir, link, entries))
    }

    fn new(dir: &Path, link: Option<PathBuf>, mut entries: Vec<Entry>) -> Self {
        let skill_file = read_skill_file(dir);
        if skill_file.is_some() {
            entries.retain(|entry| entry.path != Path::new(SKILL_FILE) || entry.kind != Kind::File);
        }
        Self {
            skill_file,
            link,
            entries,
        }
    }

    /// The skill whose folder holds only a `SKILL.md` of `text`.
    pub(super) fn of_text(text: &str) -> Self {
        Self {
            skill_file: Some(text.as_bytes().to_vec()),
            link: None,
            entries: Vec::new(),
        }
    }

    pub(super) fn revision(&self) -> ConfigRevision {
        joined(
            &text_file::revision(self.skill_file.as_deref()),
            &self.rest(),
        )
    }

    /// Whether a delete removes what the client that read `revision` saw:
    /// the same folder, or the same link. What a link leads to, the folder's
    /// or its `SKILL.md`'s, stays, so that may have changed.
    pub(super) fn is_at(&self, revision: &ConfigRevision) -> bool {
        let linked = self.link.is_some()
            || self.entries.iter().any(|entry| {
                entry.path == Path::new(SKILL_FILE) && matches!(entry.kind, Kind::Link(_))
            });
        if linked {
            halves(revision).is_some_and(|(_, rest)| rest == self.rest())
        } else {
            self.revision() == *revision
        }
    }

    pub(super) fn is_link(&self) -> bool {
        self.link.is_some()
    }

    /// The whole `SKILL.md`; `None` when there is none that is UTF-8 text.
    pub(super) fn text(&self) -> Option<&str> {
        std::str::from_utf8(self.skill_file.as_deref()?).ok()
    }

    /// The files other than `SKILL.md`, in path order.
    pub(super) fn files(&self) -> Vec<SkillFile> {
        self.entries
            .iter()
            .filter(|entry| entry.is_file() && entry.path != Path::new(SKILL_FILE))
            .map(|entry| {
                let names: Vec<_> = entry
                    .path
                    .iter()
                    .map(|name| name.to_string_lossy())
                    .collect();
                SkillFile::new(names.join("/"), entry.size)
            })
            .collect()
    }

    /// How many files the folder holds, `SKILL.md` included; `None` when
    /// some cannot be listed, or are mounted there and not its own.
    pub(super) fn count(&self) -> Option<u64> {
        if self
            .entries
            .iter()
            .any(|entry| matches!(entry.kind, Kind::Unreadable | Kind::Mount))
        {
            return None;
        }
        let others = self.entries.iter().filter(|entry| entry.is_file()).count();
        let read_apart = self.skill_file.is_some()
            && !self
                .entries
                .iter()
                .any(|entry| entry.path == Path::new(SKILL_FILE));
        Some(others as u64 + u64::from(read_apart))
    }

    /// Why the folder `dir`, which this is of, cannot be deleted whole, or
    /// not without deleting files that are not its own.
    pub(super) fn undeletable(&self, dir: &Path) -> Option<String> {
        self.entries.iter().find_map(|entry| match entry.kind {
            Kind::Unreadable => Some(format!(
                "rho cannot list {} or what is in it",
                dir.join(&entry.path).display()
            )),
            Kind::Mount => Some(mounted(&dir.join(&entry.path))),
            Kind::File | Kind::Link(_) | Kind::Folder => None,
        })
    }

    /// The half of the revision that covers everything but `SKILL.md`. A
    /// folder's own size and time say nothing its files do not, and change
    /// as a file in it is replaced.
    fn rest(&self) -> String {
        let mut hash = Sha256::new();
        if let Some(target) = &self.link {
            field(&mut hash, target.as_os_str().as_encoded_bytes());
            return hex::encode(hash.finalize());
        }
        for entry in &self.entries {
            field(&mut hash, entry.path.as_os_str().as_encoded_bytes());
            let kind: &[u8] = match &entry.kind {
                Kind::File => b"file",
                Kind::Link(target) => {
                    field(&mut hash, target.as_os_str().as_encoded_bytes());
                    b"link"
                }
                Kind::Folder => b"folder",
                Kind::Unreadable => b"unreadable",
                Kind::Mount => b"mount",
            };
            field(&mut hash, kind);
            if entry.is_file() {
                field(&mut hash, &entry.size.to_le_bytes());
                field(&mut hash, &stamp(entry.modified));
            }
        }
        hex::encode(hash.finalize())
    }
}

/// The revision `read` was, once its `SKILL.md` holds `text` instead.
/// `None` when no snapshot gave `read`.
pub(super) fn with_text(read: &ConfigRevision, text: &str) -> Option<ConfigRevision> {
    let (_, rest) = halves(read)?;
    Some(joined(&text_file::revision(Some(text.as_bytes())), rest))
}

/// Whether `revision` was read while `SKILL.md` held `bytes`.
pub(super) fn has_skill_file(revision: &ConfigRevision, bytes: &[u8]) -> bool {
    halves(revision).is_some_and(|(file, _)| file == text_file::revision(Some(bytes)).as_str())
}

fn joined(skill_file: &ConfigRevision, rest: &str) -> ConfigRevision {
    ConfigRevision::new(format!("{}.{rest}", skill_file.as_str()))
}

fn halves(revision: &ConfigRevision) -> Option<(&str, &str)> {
    revision.as_str().split_once('.')
}

impl Entry {
    fn is_file(&self) -> bool {
        match self.kind {
            Kind::File | Kind::Link(_) => true,
            Kind::Folder | Kind::Unreadable | Kind::Mount => false,
        }
    }
}

fn link_target(dir: &Path) -> io::Result<Option<PathBuf>> {
    fs::symlink_metadata(dir)?
        .is_symlink()
        .then(|| fs::read_link(dir))
        .transpose()
}

fn read_skill_file(dir: &Path) -> Option<Vec<u8>> {
    let path = dir.join(SKILL_FILE);
    // Reading a pipe would wait for good.
    path.is_file().then(|| fs::read(path).ok()).flatten()
}

/// What `dir` holds, in path order. What `SKILL.md` names there has that path,
/// however the folder spells it.
///
/// Never follows a link below it or enters another file system. What goes
/// away meanwhile is passed over. Fails with
/// [`io::ErrorKind::FileTooLarge`] when the paths take over `limit` bytes.
fn walk(dir: &Path, limit: usize) -> io::Result<Vec<Entry>> {
    let device = device(&fs::metadata(dir)?);
    let mut size = 0;
    let mut add = |entries: &mut Vec<Entry>, path: &Path, metadata: &fs::Metadata| {
        let entry = entry(dir, path, metadata, device);
        size += entry.path.as_os_str().len();
        if size > limit {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!(
                    "the names of its files alone take over the {limit} bytes an answer may \
                     (ANSWER_LIMIT)"
                ),
            ));
        }
        entries.push(entry);
        Ok(())
    };
    let mut entries = Vec::new();
    for (path, metadata) in children(dir)? {
        add(&mut entries, &path, &metadata)?;
        if let (true, Some(added)) = (is_skill_file(dir, &path), entries.last_mut()) {
            added.path = PathBuf::from(SKILL_FILE);
        }
    }
    // Those from `next` on are still to be entered.
    let mut next = 0;
    while next < entries.len() {
        if entries[next].kind == Kind::Folder {
            match children(&dir.join(&entries[next].path)) {
                Ok(found) => {
                    for (path, metadata) in found {
                        add(&mut entries, &path, &metadata)?;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => entries[next].kind = Kind::Unreadable,
            }
        }
        next += 1;
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// What is directly in `folder`, each with its own metadata.
fn children(folder: &Path) -> io::Result<Vec<(PathBuf, fs::Metadata)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = if opens_another_entry(&entry.file_name()) {
            entry.metadata()
        } else {
            fs::symlink_metadata(&path)
        };
        match metadata {
            Ok(metadata) => found.push((path, metadata)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

/// Whether `path`, directly in `dir`, is what `SKILL.md` names there, which a
/// `skill.md` is where case is ignored.
fn is_skill_file(dir: &Path, path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    name == SKILL_FILE
        || (name.eq_ignore_ascii_case(SKILL_FILE)
            && fs::symlink_metadata(dir.join(SKILL_FILE)).is_ok()
            && fs::read_dir(dir).is_ok_and(|entries| {
                entries
                    .flatten()
                    .all(|entry| entry.file_name() != SKILL_FILE)
            }))
}

/// The entry at `path`, below `dir`, which is on `device`.
fn entry(dir: &Path, path: &Path, metadata: &fs::Metadata, device: Option<u64>) -> Entry {
    let kind = if path.file_name().is_some_and(opens_another_entry) {
        Kind::Unreadable
    } else if metadata.is_symlink() {
        Kind::Link(fs::read_link(path).unwrap_or_default())
    } else if !metadata.is_dir() {
        Kind::File
    } else if self::device(metadata) == device {
        Kind::Folder
    } else {
        Kind::Mount
    };
    Entry {
        path: path.strip_prefix(dir).unwrap_or(path).to_path_buf(),
        kind,
        size: metadata.len(),
        modified: metadata.modified().ok(),
    }
}

/// The file system a file is on, where the platform tells.
#[cfg(unix)]
fn device(metadata: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(metadata.dev())
}

#[cfg(not(unix))]
fn device(_metadata: &fs::Metadata) -> Option<u64> {
    // Windows mounts one through a junction, which is a link.
    None
}

/// Why nothing below `dir` may be deleted, when a folder there is mounted
/// from elsewhere on the same file system, which its files do not tell. An
/// error means that this could not be found out.
pub(super) fn bind_mount(dir: &Path) -> io::Result<Option<String>> {
    #[cfg(target_os = "linux")]
    {
        let unchecked = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("could not check /proc/self/mountinfo for mounts in it: {error}"),
            )
        };
        let dir = dir.canonicalize().map_err(unchecked)?;
        let mounts = fs::read("/proc/self/mountinfo").map_err(unchecked)?;
        Ok(mount_points(&mounts)
            .into_iter()
            .find(|mount| mount.starts_with(&dir))
            .map(|mount| mounted(&mount)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(None)
    }
}

fn mounted(path: &Path) -> String {
    format!("other files are mounted on {}", path.display())
}

/// The mount points of a `/proc/self/mountinfo`: the fifth word of each
/// line, in which `\040` and the like stand for a space, tab, newline or
/// backslash.
#[cfg(target_os = "linux")]
fn mount_points(mountinfo: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let decode = |word: &[u8]| {
        let mut bytes = Vec::with_capacity(word.len());
        let mut rest = word;
        while let Some((&byte, after)) = rest.split_first() {
            let code = (byte == b'\\')
                .then(|| after.get(..3))
                .flatten()
                .and_then(|digits| std::str::from_utf8(digits).ok())
                .and_then(|digits| u8::from_str_radix(digits, 8).ok());
            bytes.push(code.unwrap_or(byte));
            rest = if code.is_some() { &after[3..] } else { after };
        }
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    };
    mountinfo
        .split(|byte| *byte == b'\n')
        .filter_map(|line| line.split(|byte| *byte == b' ').nth(4))
        .map(decode)
        .collect()
}

/// Adds `bytes` with their length, so two fields never read as one.
fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

/// `time` as bytes, whichever side of 1970 it is on.
fn stamp(time: Option<SystemTime>) -> Vec<u8> {
    let (side, since) = match time.map(|time| time.duration_since(SystemTime::UNIX_EPOCH)) {
        None => (0, Duration::ZERO),
        Some(Ok(after)) => (1, after),
        Some(Err(before)) => (2, before.duration()),
    };
    let mut bytes = vec![side];
    bytes.extend(since.as_nanos().to_le_bytes());
    bytes
}

#[cfg(all(test, target_os = "linux"))]
#[path = "folder_tests.rs"]
mod tests;
