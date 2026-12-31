//! What `rho/git/repos` reads of a folder's repository from its `.git`
//! files alone, as rho-ui reads one on its own machine: the top of its work
//! tree, what `HEAD` names and `origin`'s URL. Running git for them took 3
//! processes a folder, each ~9.5 ms through a version manager's shim.
//!
//! Each answer is the one git gives, or [`AskGit`] wherever git could
//! decide otherwise, and the caller runs git: for a repository another user
//! owns (`safe.directory`), one with extensions or a work tree elsewhere, a
//! search that meets a bare repository, a `HEAD` or branch git might not
//! read as written, a config that includes others or holds a line this does
//! not read as git surely would, and on Windows, where git checks owners by
//! SID. Only the repository's own config is read: an `origin` that only the
//! global or system config names is not seen, nor a global config so broken
//! git stops.
//!
//! The repositories a folder in no repository holds (`folder_repos`) are
//! read the same way, with what their `origin`'s default branch is and when
//! they were last used ([`Files::held`]).

use std::{
    fs::Metadata,
    io::Read as _,
    path::{Path, PathBuf},
    time::SystemTime,
};

use rho_protocol::{
    methods::{GitHead, GitRepo},
    ClientEnvironment,
};

use super::canonical;
use rho_git::git::{git_dir_at, is_missing, may_have, open_regular, read_small, same_device};

/// The files alone could answer otherwise than git: ask git.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AskGit;

/// The work tree a folder is in, as its `.git` files say.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Checkout {
    /// Its top, resolved, as `rev-parse --show-toplevel` names it.
    pub(super) top: PathBuf,
    pub(super) repo: GitRepo,
}

/// What a repository a folder holds says of itself, as [`Files::held`]
/// reads it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Held {
    pub(super) repo: GitRepo,
    /// The branch `refs/remotes/origin/HEAD` names, as a clone or `git
    /// remote set-head` kept it: `origin`'s default branch.
    pub(super) origin_head: Option<String>,
    /// When its `HEAD` or its index last changed, whichever is later: when
    /// it was last used.
    pub(super) used: Option<SystemTime>,
}

/// Where a work tree's repository keeps its files.
struct Dirs {
    /// Its own: `HEAD` and the index.
    git_dir: PathBuf,
    /// The one its repository's worktrees share: refs and config.
    common_dir: PathBuf,
}

/// Variables in git's environment that change what it finds or reads: a
/// search stopped early, config given another way, or, for root, the user
/// whose repositories it takes as its own. [`rho_git::git::LOCATION_ENV`]
/// are removed from it.
const GIT_READS_OTHERWISE: &[&str] = &[
    "GIT_CEILING_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_TEST_ASSUME_DIFFERENT_OWNER",
    "SUDO_UID",
];

/// The most of a repository's config read; a longer one is git's to read.
//
// The largest of the 28 repository configs under one developer's home was
// 19 KB, mostly `[branch]` sections (2026-12-03). A tripwire: past it the
// folder is answered by git, as before, only slower.
const CONFIG_BYTES: u64 = 1 << 20;

/// Reads folders' `.git` files for git running with an environment the
/// files can answer for; see [`Files::for_environment`].
#[derive(Clone, Copy, Debug)]
pub(super) struct Files(());

impl Files {
    /// A reader for git running with `environment`, unless git there reads
    /// otherwise than the files say: on Windows, where git checks owners by
    /// SID, which this does not read, or with any of
    /// [`GIT_READS_OTHERWISE`].
    pub(super) fn for_environment(environment: &ClientEnvironment) -> Option<Self> {
        let moved = environment
            .iter()
            .any(|(name, _)| GIT_READS_OTHERWISE.contains(&name));
        (cfg!(unix) && !moved).then_some(Self(()))
    }

    /// The work tree `folder` is in, which git running in `folder` would
    /// find; `None` when git would find none, as for a folder that is gone
    /// or is a file, which git cannot start in.
    pub(super) fn read(self, folder: &Path) -> Result<Option<Checkout>, AskGit> {
        Ok(self.read_dirs(folder)?.map(|(checkout, _)| checkout))
    }

    /// What the repository at `top`, which has a `.git` of its own, says
    /// of itself, as [`Self::read`] reads it, with its `origin`'s default
    /// branch and when it was last used; `None` when it is gone.
    pub(super) fn held(self, top: &Path) -> Result<Option<Held>, AskGit> {
        let Some((Checkout { repo, .. }, dirs)) = self.read_dirs(top)? else {
            return Ok(None);
        };
        let origin_head =
            read_small(&dirs.common_dir.join("refs/remotes/origin/HEAD")).and_then(|text| {
                let GitHead::Branch { reference } = head_as_written(&text)? else {
                    return None;
                };
                reference
                    .strip_prefix("refs/remotes/origin/")
                    .map(str::to_owned)
            });
        let used = ["HEAD", "index"]
            .into_iter()
            .filter_map(|file| std::fs::metadata(dirs.git_dir.join(file)).ok())
            .filter_map(|metadata| metadata.modified().ok())
            .max();
        Ok(Some(Held {
            repo,
            origin_head,
            used,
        }))
    }

    /// [`Self::read`], with where the repository keeps its files.
    fn read_dirs(self, folder: &Path) -> Result<Option<(Checkout, Dirs)>, AskGit> {
        let real = match canonical(folder) {
            Ok(real) => real,
            Err(error) if is_missing(&error) => return Ok(None),
            Err(_) => return Err(AskGit),
        };
        // Through `.`, so a folder git cannot enter is git's to judge.
        let Some(start) = stat(&real.join("."))? else {
            return Ok(None);
        };
        for dir in real.ancestors() {
            let here = stat(dir)?.ok_or(AskGit)?;
            // Git stops its search at a mount, finding no repository.
            if !same_device(&here, &start) {
                return Ok(None);
            }
            if let Some(dot_git) = stat(&dir.join(".git"))? {
                return checkout(dir, &here, &dot_git).map(Some);
            }
            // A bare repository, or a git dir itself.
            if stat(&dir.join("HEAD"))?.is_some() {
                return Err(AskGit);
            }
        }
        Ok(None)
    }
}

/// The work tree at `top` (its metadata `top_metadata`), whose `.git` is
/// `dot_git`, as git reads it once its search found `.git` there.
fn checkout(
    top: &Path,
    top_metadata: &Metadata,
    dot_git: &Metadata,
) -> Result<(Checkout, Dirs), AskGit> {
    let dot_git_path = top.join(".git");
    // Before reading anything another user could have put there.
    if !owned_by_me(top_metadata) || !is_mine(&dot_git_path)? {
        return Err(AskGit);
    }
    let git_dir = if dot_git.is_dir() {
        dot_git_path.clone()
    } else {
        // A linked worktree's or a submodule's: `gitdir: <path>`, relative
        // to the top.
        top.join(pointer(&dot_git_path, "gitdir: ")?)
    };
    stat(&git_dir)?.filter(Metadata::is_dir).ok_or(AskGit)?;
    if !is_mine(&git_dir)? {
        return Err(AskGit);
    }
    // A linked worktree's git dir names the one its repository's worktrees
    // share, relative to itself.
    let commondir = git_dir.join("commondir");
    let linked = stat(&commondir)?.is_some();
    let common_dir = if linked {
        git_dir.join(pointer(&commondir, "")?)
    } else {
        git_dir.clone()
    };
    for part in ["objects", "refs"] {
        stat(&common_dir.join(part))?
            .filter(Metadata::is_dir)
            .ok_or(AskGit)?;
    }
    let head = head(&git_dir, &common_dir)?;
    let config = read_config(&common_dir.join("config"))?;
    if config.unsure {
        return Err(AskGit);
    }
    let not_bare = config.bare.as_deref().is_none_or(|bare| {
        ["false", "no", "off", "0"].contains(&bare.to_ascii_lowercase().as_str())
    });
    // Version 1 differs only in reading extensions, which git decides.
    let format_known = config
        .format_version
        .as_deref()
        .is_none_or(|version| version == "0" || version == "1");
    let work_tree_here = match &config.work_tree {
        None => true,
        Some(work_tree) => {
            !linked && canonical(&git_dir.join(work_tree)).is_ok_and(|work_tree| work_tree == top)
        }
    };
    // Git reads no `core.bare` in a linked worktree, as a bare
    // repository's worktree.
    if !(linked || not_bare) || !format_known || config.extensions || !work_tree_here {
        return Err(AskGit);
    }
    let checkout = Checkout {
        top: top.to_path_buf(),
        repo: GitRepo::new(Some(head), config.origin_url),
    };
    Ok((
        checkout,
        Dirs {
            git_dir,
            common_dir,
        },
    ))
}

/// Whether the repository at `top`, which has a `.git` of its own, surely is
/// bare, so has no files checked out there, as one with its worktrees beside
/// its `.git`. A linked worktree of a bare one is not.
//
// Read whatever git's environment and platform, unlike [`Files`]: it takes no
// more than the config saying so. Git shows no files in one marked bare by
// mistake either.
pub(super) fn is_bare(top: &Path) -> bool {
    let Some(git_dir) = git_dir_at(top) else {
        return false;
    };
    if may_have(&git_dir, "commondir") {
        return false;
    }
    let Ok(config) = read_config(&git_dir.join("config")) else {
        return false;
    };
    // Which may set both, over the config.
    let own = match config.worktree_config.as_deref().is_some_and(is_true) {
        true => read_config(&git_dir.join("config.worktree")),
        false => Ok(Config::default()),
    };
    let Ok(own) = own else {
        return false;
    };
    let bare = own.bare.or(config.bare);
    bare.as_deref().is_some_and(is_true) && own.work_tree.or(config.work_tree).is_none()
}

/// Whether a config `value` is one git takes for true.
fn is_true(value: &str) -> bool {
    ["true", "yes", "on", "1"].contains(&value.to_ascii_lowercase().as_str())
}

/// The config file at `path`, when git surely reads it as [`parse_config`]
/// does. Git reads a missing one as an empty one.
fn read_config(path: &Path) -> Result<Config, AskGit> {
    if stat(path)?.is_none() {
        return Ok(Config::default());
    }
    let (file, metadata) = open_regular(path).map_err(|_| AskGit)?.ok_or(AskGit)?;
    if metadata.len() > CONFIG_BYTES {
        return Err(AskGit);
    }
    let mut text = String::new();
    file.take(CONFIG_BYTES)
        .read_to_string(&mut text)
        .map_err(|_| AskGit)?;
    parse_config(&text).ok_or(AskGit)
}

/// The path a git pointer file at `path` holds after `tag`, as git reads
/// it: the file is that one line, ended by a newline or not. Git refuses
/// one padded with blanks or holding more lines, so that is its to judge.
fn pointer(path: &Path, tag: &str) -> Result<String, AskGit> {
    let text = read_small(path).ok_or(AskGit)?;
    let line = text.strip_suffix('\n').unwrap_or(&text);
    let target = line.strip_prefix(tag).ok_or(AskGit)?;
    let plain = !target.is_empty()
        && !target.contains(['\n', '\r'])
        && target.trim_matches([' ', '\t']) == target;
    plain.then(|| target.to_owned()).ok_or(AskGit)
}

/// What the `HEAD` in `git_dir` names, as `symbolic-ref -q HEAD` or else
/// `rev-parse -q --verify HEAD` prints it. A branch git might not read as
/// one, as a symbolic ref it follows or a ref file it cannot read, is git's
/// to name.
fn head(git_dir: &Path, common_dir: &Path) -> Result<GitHead, AskGit> {
    let path = git_dir.join("HEAD");
    // An old git's symlinked `HEAD`, which names its branch by its target.
    if is_symlink(&path)? {
        return Err(AskGit);
    }
    let text = read_small(&path).ok_or(AskGit)?;
    let head = head_as_written(&text).ok_or(AskGit)?;
    if let GitHead::Branch { reference } = &head {
        let dirs: &[&Path] = if git_dir == common_dir {
            &[git_dir]
        } else {
            &[git_dir, common_dir]
        };
        for dir in dirs {
            if !is_plain_branch(&dir.join(reference))? {
                return Err(AskGit);
            }
        }
    }
    Ok(head)
}

/// Whether the loose ref at `path`, if any, leaves its name the branch
/// `symbolic-ref` prints: none there, as for an unborn or packed branch, a
/// folder, which git passes over, or a file holding a whole commit. Git
/// follows a symbolic ref, as a file or a symlink, and fails on a file it
/// cannot read, as an empty one after a crash.
fn is_plain_branch(path: &Path) -> Result<bool, AskGit> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if is_missing(&error) => return Ok(true),
        Err(_) => return Err(AskGit),
    };
    if metadata.is_dir() {
        return Ok(true);
    }
    if !metadata.is_file() {
        return Ok(false);
    }
    let text = read_small(path).ok_or(AskGit)?;
    Ok(matches!(
        head_as_written(&text),
        Some(GitHead::Detached { .. })
    ))
}

/// A `HEAD` file's text, when it is one line naming a ref (`ref:
/// refs/...`) or a whole commit, as git writes it. Stricter than
/// `machine_fs::parse_head`, which names what a `HEAD` looks like.
fn head_as_written(text: &str) -> Option<GitHead> {
    let line = text.strip_suffix('\n').unwrap_or(text);
    if let Some(reference) = line.strip_prefix("ref: ") {
        return is_plain_ref(reference).then(|| GitHead::Branch {
            reference: reference.to_owned(),
        });
    }
    let commit = line.len() == 40 && line.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    commit.then(|| GitHead::Detached {
        commit: line.to_owned(),
    })
}

/// Whether `reference` is a ref under `refs/` whose name git surely takes
/// (`git check-ref-format`): parts of ASCII letters, digits and `-_+.`,
/// none empty, starting or ending with `.` or ending with `.lock`, and no
/// `..`. Git names no branch for a `HEAD` naming one it refuses; a name
/// past these is its to judge.
fn is_plain_ref(reference: &str) -> bool {
    reference.starts_with("refs/")
        && !reference.contains("..")
        && reference.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_+.".contains(c))
        })
}

/// What `repos` reads of a repository's config, each the last value given.
#[derive(Debug, Default, PartialEq, Eq)]
struct Config {
    /// `core.repositoryformatversion`.
    format_version: Option<String>,
    /// `core.bare`.
    bare: Option<String>,
    /// `core.worktree`.
    work_tree: Option<String>,
    /// Whether it has an `[extensions]` section.
    extensions: bool,
    /// `extensions.worktreeConfig`.
    worktree_config: Option<String>,
    /// `remote.origin.url`.
    origin_url: Option<String>,
    /// Whether another value, `origin_url`'s among them, is one git reads
    /// otherwise than it is written, such as a quoted one.
    unsure: bool,
}

/// A config file's `text` as git reads it, as far as [`Config`] goes;
/// `None` for any line this does not read as git surely would, such as an
/// include, a value continued on the next line, or a legacy `[section.sub]`
/// header, and for a quoted or escaped value of a key that says what the
/// repository is.
fn parse_config(text: &str) -> Option<Config> {
    let mut config = Config::default();
    let mut section: Option<(String, Option<&str>)> = None;
    for line in text.lines() {
        let line = line.trim_start_matches([' ', '\t']);
        if is_blank(line) {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let (header, rest) = header.split_once(']')?;
            if !is_blank(rest) {
                return None;
            }
            let (name, subsection) = match header.split_once([' ', '\t']) {
                None => (header, None),
                Some((name, quoted)) => {
                    let quoted = quoted.trim_start_matches([' ', '\t']);
                    let subsection = quoted.strip_prefix('"')?.strip_suffix('"')?;
                    if subsection.contains(['"', '\\']) {
                        return None;
                    }
                    (name, Some(subsection))
                }
            };
            if name.is_empty() || !name.chars().all(is_name_char) {
                return None;
            }
            let name = name.to_ascii_lowercase();
            if name == "include" || name == "includeif" {
                return None;
            }
            config.extensions |= name == "extensions";
            section = Some((name, subsection));
            continue;
        }
        let end = line.find(|c| !is_name_char(c)).unwrap_or(line.len());
        let (key, rest) = line.split_at(end);
        if !key.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        let (name, subsection) = section.as_ref()?;
        let rest = rest.trim_start_matches([' ', '\t']);
        // `key` alone is true: for one of these keys, git's to read. Git
        // refuses anything else after a key but `=`, a comment included.
        let written = match rest.is_empty() {
            true => None,
            false => Some(rest.strip_prefix('=')?),
        };
        let value = written.and_then(plain_value);
        if value.is_none() && rest.ends_with('\\') {
            return None;
        }
        let slot = match (
            name.as_str(),
            *subsection,
            key.to_ascii_lowercase().as_str(),
        ) {
            ("core", None, "repositoryformatversion") => &mut config.format_version,
            ("core", None, "bare") => &mut config.bare,
            ("core", None, "worktree") => &mut config.work_tree,
            ("extensions", None, "worktreeconfig") => &mut config.worktree_config,
            ("remote", Some("origin"), "url") => {
                config.unsure |= value.is_none();
                config.origin_url = value;
                continue;
            }
            _ => {
                config.unsure |= written.is_some() && value.is_none();
                continue;
            }
        };
        *slot = Some(value?);
    }
    Some(config)
}

/// A value after its `=`, unquoted: git's, less a comment and the blanks
/// around it, with the ones within kept. `None` for one with a quote, an
/// escape, a continued line, or a control character, such as a tab or a
/// lone carriage return, which git rewrites.
fn plain_value(value: &str) -> Option<String> {
    let value = value.split(['#', ';']).next().unwrap_or_default();
    let value = value.trim_matches([' ', '\t']);
    if value.contains(['"', '\\']) || value.contains(char::is_control) {
        return None;
    }
    Some(value.to_owned())
}

/// A config line part that is empty or a comment.
fn is_blank(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t']);
    rest.is_empty() || rest.starts_with(['#', ';'])
}

/// A character of a section or key name.
fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

/// What is at `path`, through any symlink: `None` when nothing is, and an
/// error git might read otherwise, as a folder it may not search, its to
/// judge.
fn stat(path: &Path) -> Result<Option<Metadata>, AskGit> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if is_missing(&error) => Ok(None),
        Err(_) => Err(AskGit),
    }
}

/// Whether `path` is a symlink, read without following it.
fn is_symlink(path: &Path) -> Result<bool, AskGit> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_symlink()),
        Err(error) if is_missing(&error) => Ok(false),
        Err(_) => Err(AskGit),
    }
}

/// Whether the daemon's user owns `path`, both the link and what it names
/// when it is a symlink, so the answer holds whichever git checks.
fn is_mine(path: &Path) -> Result<bool, AskGit> {
    let link = std::fs::symlink_metadata(path).map_err(|_| AskGit)?;
    let target = stat(path)?.ok_or(AskGit)?;
    Ok(owned_by_me(&link) && owned_by_me(&target))
}

/// Whether the daemon's user owns what `metadata` is of, as git checks the
/// work tree, its `.git` and its git dir before reading them.
#[cfg(unix)]
fn owned_by_me(metadata: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    // SAFETY: geteuid has no arguments or memory-safety preconditions.
    metadata.uid() == unsafe { libc::geteuid() }
}

/// Not reached: [`Files::for_environment`] leaves Windows to git.
#[cfg(not(unix))]
fn owned_by_me(_: &Metadata) -> bool {
    false
}

#[cfg(test)]
#[path = "dot_git_tests.rs"]
mod tests;
