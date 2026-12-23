//! What a folder of the worktree directory is, and what deleting it loses.
//!
//! The counts are what a person agrees to lose, and what cleanup, which asks
//! nobody, takes to be all there is, so whatever git would not show is either
//! counted (edits hidden with `assume-unchanged` or `skip-worktree`) or keeps
//! the folder ([`Unfit`]): commits of another repository inside it, or
//! anything unreadable. The exceptions are what is inside a folder git
//! ignores, which goes unread, commits only the worktree's reflog still names,
//! as amending leaves behind, and what a clean filter of the repository's
//! leaves out of a commit, such as a notebook's output.
//!
//! Git is told where the repository is rather than finding it from the
//! folder, so a folder set aside reads as it did in its place, and git
//! records nothing about where it is meanwhile.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::UNIX_EPOCH,
};

use rho_protocol::WorktreeLoss;
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

use super::{answered, canonical, command, mounts, repository, succeeded, WorktreeError};

/// What a folder of the worktree directory is.
#[derive(Clone, Debug)]
pub(crate) enum Folder {
    /// A git worktree, and what it had checked out when last read: by
    /// [`identify`], then by each [`survey`].
    Worktree(Linked, Head),
    /// No longer a git worktree: it has no `.git` file, or one naming a
    /// place that is gone.
    Leftover,
}

/// A git worktree, by what its repository keeps of it.
#[derive(Clone, Debug)]
pub(crate) struct Linked {
    /// The directory in the repository that holds its `HEAD` and index.
    pub(super) admin: PathBuf,
    /// The Git directory all the repository's worktrees share.
    pub(crate) common: PathBuf,
}

/// What a worktree has checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Head {
    Branch { name: String, commit: String },
    Detached { commit: String },
}

impl Head {
    pub(crate) fn commit(&self) -> &str {
        match self {
            Self::Branch { commit, .. } | Self::Detached { commit } => commit,
        }
    }

    pub(crate) fn branch(&self) -> Option<&str> {
        match self {
            Self::Branch { name, .. } => Some(name),
            Self::Detached { .. } => None,
        }
    }
}

/// Why a folder can't be deleted, whoever uses it.
#[derive(Debug)]
pub(crate) enum Unfit {
    /// Another repository, or a submodule's, is at this path inside it.
    HoldsRepository(PathBuf),
    /// Git or rho couldn't read all of it.
    Unreadable(String),
}

impl From<WorktreeError> for Unfit {
    fn from(error: WorktreeError) -> Self {
        Self::Unreadable(error.to_string())
    }
}

/// What deleting a folder loses.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Survey {
    pub(crate) loss: WorktreeLoss,
    /// Stands for everything [`Self::loss`] counts: a digest of what is
    /// checked out, and of each lost file's name, size and times.
    pub(crate) seen: String,
}

impl Survey {
    /// Whether the folder holds anything no commit does.
    pub(crate) fn has_changes(&self) -> bool {
        !matches!(
            self.loss,
            WorktreeLoss::Worktree {
                changed: 0,
                untracked: 0,
                ..
            }
        )
    }
}

/// What the folder at `dir`, canonical and in its place, is.
pub(crate) async fn identify(dir: &Path) -> Result<Folder, Unfit> {
    let Some(admin) = admin_named_by(dir)? else {
        return Ok(Folder::Leftover);
    };
    // The other way around, before git runs here: git records a copy of a
    // worktree as the worktree itself when it runs in the copy.
    let gitdir = admin.join("gitdir");
    let named = crate::git::read_small(&gitdir)
        .ok_or_else(|| Unfit::Unreadable(format!("could not read {}", gitdir.display())))?;
    let named = admin.join(named.trim_end_matches(['\r', '\n']));
    let of = named.parent().and_then(|parent| canonical(parent).ok());
    if of.as_deref() != Some(dir) {
        return Err(Unfit::Unreadable(format!(
            "its repository has the worktree at {}",
            named.parent().unwrap_or(&named).display()
        )));
    }
    let checkout = repository::checkout(dir).await?;
    if checkout.root != dir
        || checkout.admin != admin
        || checkout.admin == checkout.common
        || checkout.common.starts_with(dir)
    {
        return Err(Unfit::Unreadable("it is not a linked worktree".to_owned()));
    }
    let linked = Linked {
        admin,
        common: checkout.common,
    };
    let head = linked.head().await?;
    Ok(Folder::Worktree(linked, head))
}

/// The canonical directory the `.git` file of `dir` names, `None` when it
/// has no such file or that directory is gone.
fn admin_named_by(dir: &Path) -> Result<Option<PathBuf>, Unfit> {
    let pointer = dir.join(".git");
    let unreadable = |detail: String| Unfit::Unreadable(format!("{}: {detail}", pointer.display()));
    let metadata = match std::fs::symlink_metadata(&pointer) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error.to_string())),
    };
    if metadata.is_dir() {
        return Err(Unfit::HoldsRepository(PathBuf::from(".")));
    }
    if !metadata.is_file() {
        return Err(unreadable("not a file".to_owned()));
    }
    let admin = crate::git::git_dir_at(dir)
        .ok_or_else(|| unreadable("it names no Git directory".to_owned()))?;
    match std::fs::metadata(&admin) {
        Ok(_) => Ok(Some(canonical(&admin)?)),
        Err(error) if crate::git::is_missing(&error) => Ok(None),
        Err(error) => Err(unreadable(error.to_string())),
    }
}

/// What deleting `folder`, now at `dir`, loses. It leaves in `folder` the head
/// the loss is of, since that says whether its commits stay: a branch keeps
/// those that a detached head loses.
pub(crate) async fn survey(dir: &Path, folder: &mut Folder) -> Result<Survey, Unfit> {
    if let Some(mount) = mounts::inside(dir)? {
        return Err(Unfit::Unreadable(format!(
            "something else is mounted at {}, which deleting it would empty",
            mount.display()
        )));
    }
    match folder {
        Folder::Worktree(linked, head) => {
            let (survey, surveyed) = linked.survey(dir).await?;
            *head = surveyed;
            Ok(survey)
        }
        Folder::Leftover => {
            if admin_named_by(dir)?.is_some() {
                return Err(Unfit::Unreadable("it became a git worktree".to_owned()));
            }
            survey_leftover(dir).await
        }
    }
}

async fn survey_leftover(dir: &Path) -> Result<Survey, Unfit> {
    let files = walk(dir, HashSet::new()).await?;
    let mut digest = Sha256::new();
    add(&mut digest, b"leftover");
    add_files(&mut digest, dir, &files);
    Ok(Survey {
        loss: WorktreeLoss::Leftover {
            files: files.len() as u64,
        },
        seen: hex::encode(digest.finalize()),
    })
}

impl Linked {
    /// The worktree of `path`, deleted and now at `dir`, if its repository
    /// still has it.
    pub(crate) fn left_at(dir: &Path, path: &Path) -> Result<Option<Self>, Unfit> {
        let Some(admin) = admin_named_by(dir)? else {
            return Ok(None);
        };
        let read = |name: &str| {
            let file = admin.join(name);
            crate::git::read_small(&file)
                .map(|named| admin.join(named.trim_end_matches(['\r', '\n'])))
                .ok_or_else(|| Unfit::Unreadable(format!("could not read {}", file.display())))
        };
        // A path that is gone: only the folder it was in can be resolved.
        let same = read("gitdir")?.parent().is_some_and(|named| {
            named.file_name() == path.file_name()
                && named
                    .parent()
                    .and_then(|root| canonical(root).ok())
                    .as_deref()
                    == path.parent()
        });
        if !same {
            return Ok(None);
        }
        let common = canonical(&read("commondir")?)?;
        Ok(Some(Self { admin, common }))
    }

    /// Whether `git worktree lock` locked it.
    pub(crate) fn locked(&self) -> bool {
        self.admin.join("locked").exists()
    }

    /// When its checkout last moved, by a commit, checkout, or reset in it.
    pub(crate) fn moved_at(&self) -> Option<std::time::SystemTime> {
        super::moved_at(&self.admin)
    }

    /// What it has checked out, the commit and the branch in one reading.
    pub(crate) async fn head(&self) -> Result<Head, WorktreeError> {
        // The commit, then the whole name of its branch, or `HEAD` for none.
        let read = [
            // Else git names no branch when another ref is called `HEAD` too.
            "-c",
            "core.warnAmbiguousRefs=false",
            "rev-parse",
            "HEAD^{commit}",
            "--symbolic-full-name",
            "HEAD",
        ];
        let read = in_git_dir(&self.admin, read);
        let failed = |detail: &str| WorktreeError::Git {
            action: "rev-parse".to_owned(),
            repository: self.admin.clone(),
            detail: detail.to_owned(),
        };
        let read = match succeeded(&self.admin, "rev-parse", read).await {
            Ok(read) => read,
            Err(error) => {
                // Git's own words for a branch without a commit are of
                // arguments and revisions.
                let verify = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
                let verify = in_git_dir(&self.admin, verify);
                return Err(match answered(&self.admin, "rev-parse", verify).await {
                    Ok(None) => failed("it has no commit checked out"),
                    Ok(Some(_)) | Err(_) => error,
                });
            }
        };
        match read.split_once('\n') {
            Some((commit, "HEAD")) => Ok(Head::Detached {
                commit: commit.to_owned(),
            }),
            named => named
                .and_then(|(commit, branch)| {
                    Some(Head::Branch {
                        name: branch.strip_prefix("refs/heads/")?.to_owned(),
                        commit: commit.to_owned(),
                    })
                })
                .ok_or_else(|| failed("its HEAD names no branch")),
        }
    }

    /// Has git forget the worktree, whose place `path` is empty, with
    /// everything the repository keeps of it. Branches stay. Git refuses a
    /// locked one.
    pub(crate) async fn forget(&self, path: &Path) -> Result<(), WorktreeError> {
        let args: [&OsStr; 4] = [
            "worktree".as_ref(),
            "remove".as_ref(),
            "--force".as_ref(),
            path.as_os_str(),
        ];
        succeeded(
            &self.common,
            "worktree remove",
            in_git_dir(&self.common, args),
        )
        .await
        .map(drop)
    }

    /// What deleting it, now at `dir`, loses, and the head that is of.
    async fn survey(&self, dir: &Path) -> Result<(Survey, Head), Unfit> {
        self.refuse_hidden_commits().await?;
        self.refuse_unfinished().await?;
        let head = self.head().await?;
        let listed = ["ls-files", "-v", "-s", "-z"];
        let index = self.git(dir, None, &listed, None).await?;
        let index = index_entries(&index)?;
        let mut status = self.status(dir, &index).await?;
        let ignored = std::mem::take(&mut status.ignored);
        // Not only for the repositories among them: git says nothing of a
        // file where it tracks a submodule that is not checked out, as none
        // is in a new worktree.
        let on_disk = walk(dir, ignored).await?;
        let known: HashSet<PathBuf> = index
            .iter()
            .map(|entry| os_path(entry.path))
            .chain(status.files.iter().cloned())
            .chain([PathBuf::from(".git")])
            .collect();
        for file in on_disk {
            if !known.contains(&file) {
                status.untracked += 1;
                status.files.push(file);
            }
        }
        let commits = self.commits(&head).await?;
        let mut digest = Sha256::new();
        add(&mut digest, b"worktree");
        add(&mut digest, head.branch().unwrap_or_default().as_bytes());
        add(&mut digest, head.commit().as_bytes());
        for count in [status.changed, status.untracked, commits] {
            add(&mut digest, &count.to_le_bytes());
        }
        for entry in &status.entries {
            add(&mut digest, entry);
        }
        add_files(&mut digest, dir, &status.files);
        let survey = Survey {
            loss: WorktreeLoss::Worktree {
                changed: status.changed,
                untracked: status.untracked,
                commits,
            },
            seen: hex::encode(digest.finalize()),
        };
        Ok((survey, head))
    }

    /// Refuses a worktree whose repository keeps commits for it that go
    /// with it and that no count shows.
    async fn refuse_hidden_commits(&self) -> Result<(), Unfit> {
        // A submodule's own repository, which stays when the submodule is
        // no longer checked out.
        let modules = self.admin.join("modules");
        if let Some(module) = first_repository(&modules)
            .map_err(|error| Unfit::Unreadable(format!("{}: {error}", modules.display())))?
        {
            return Err(Unfit::HoldsRepository(module));
        }
        let own = [
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "refs/worktree/",
        ];
        let own = in_git_dir(&self.admin, own);
        let own = succeeded(&self.admin, "for-each-ref", own).await?;
        if !own.is_empty() {
            return Err(Unfit::Unreadable(format!(
                "only this worktree has {own}, which goes with it; delete that ref first"
            )));
        }
        Ok(())
    }

    /// Refuses a worktree in the middle of an operation that may hold commits
    /// or stashed changes nothing else does, such as those a rebase has yet
    /// to replay. Git names them in many places, so any such operation keeps
    /// the worktree, not only one known to hold some.
    async fn refuse_unfinished(&self) -> Result<(), Unfit> {
        // Each there only while its operation is under way.
        const FILES: [(&str, &str); 5] = [
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase or `git am`"),
            ("MERGE_HEAD", "merge"),
            ("BISECT_START", "bisect"),
            ("sequencer", "cherry-pick or revert"),
        ];
        // Refs, which a repository may keep elsewhere than in files.
        const REFS: [(&str, &str); 3] = [
            // All a squash merge that stopped on a conflict leaves.
            ("MERGE_AUTOSTASH", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
        ];
        let mut under_way = None;
        for (file, operation) in FILES {
            if super::present(&self.admin.join(file))? {
                under_way = Some(operation);
            }
        }
        for (name, operation) in REFS {
            let verify = ["rev-parse", "--verify", "--quiet", name];
            let verify = in_git_dir(&self.admin, verify);
            if answered(&self.admin, "rev-parse", verify).await?.is_some() {
                under_way = Some(operation);
            }
        }
        match under_way {
            None => Ok(()),
            Some(operation) => Err(Unfit::Unreadable(format!(
                "a {operation} is under way in it, which may hold commits or changes nothing else has; finish or abort it first"
            ))),
        }
    }

    /// How many commits `head` has that are on no other branch, tag or
    /// remote branch.
    async fn commits(&self, head: &Head) -> Result<u64, WorktreeError> {
        let own = head.branch().map(|branch| format!("--exclude={branch}"));
        let args = ["rev-list", "--count", head.commit(), "--not"]
            .into_iter()
            .chain(own.as_deref())
            .chain(["--branches", "--tags", "--remotes"]);
        let args = in_git_dir(&self.common, args);
        let count = succeeded(&self.common, "rev-list", args).await?;
        count.parse().map_err(|_| WorktreeError::Git {
            action: "rev-list".to_owned(),
            repository: self.common.clone(),
            detail: format!("git counted {count:?} commits"),
        })
    }

    /// Every uncommitted change in the folder now at `dir`, hidden edits
    /// included.
    async fn status(&self, dir: &Path, index: &[IndexEntry<'_>]) -> Result<Status, Unfit> {
        let revealed = self.reveal_hidden_edits(dir, index).await?;
        let index = revealed.as_ref().map(|(_, index)| index.as_path());
        let printed = self
            .git(
                dir,
                index,
                &[
                    "status",
                    "--porcelain=v2",
                    "-z",
                    "--untracked-files=all",
                    "--ignored=matching",
                    "--ignore-submodules=none",
                    "--find-renames",
                ],
                None,
            )
            .await?;
        Status::parse(&printed)
    }

    /// A copy of the index that hides no edit from `git status`; `None` when
    /// the index hides none. Files marked `assume-unchanged`, or
    /// `skip-worktree` though they are on disk, are marked neither there. A
    /// `skip-worktree` file that is not on disk is one a sparse checkout left
    /// out, so nothing of it is lost.
    ///
    /// The copy has no size or times of those files, so that git compares
    /// their content. The index's own can't be trusted: git doesn't refresh
    /// them while a file is marked, so an edit that keeps the size, made in the
    /// second they were recorded, never shows in them.
    async fn reveal_hidden_edits(
        &self,
        dir: &Path,
        index: &[IndexEntry<'_>],
    ) -> Result<Option<(tempfile::TempDir, PathBuf)>, Unfit> {
        let mut marked = Vec::new();
        for entry in index {
            let on_disk = || std::fs::symlink_metadata(dir.join(os_path(entry.path))).is_ok();
            let skipped = entry.tag.eq_ignore_ascii_case(&b'S');
            let hides = match skipped {
                true => on_disk(),
                false => entry.tag.is_ascii_lowercase(),
            };
            if hides {
                marked.extend_from_slice(entry.staged);
                marked.push(0);
            }
        }
        if marked.is_empty() {
            return Ok(None);
        }
        let (copy, index) = self.copy_index().map_err(|error| {
            Unfit::Unreadable(format!("could not read its hidden edits: {error}"))
        })?;
        // Replaces each whole entry, its marks and what is recorded of it too.
        let args = ["update-index", "-z", "--index-info"];
        self.git(dir, Some(&index), &args, Some(&marked)).await?;
        Ok(Some((copy, index)))
    }

    /// Copies the index with its time: git reads a file again when it
    /// changed as late as the index was written.
    fn copy_index(&self) -> std::io::Result<(tempfile::TempDir, PathBuf)> {
        let index = self.admin.join("index");
        let copy = tempfile::tempdir()?;
        let path = copy.path().join("index");
        std::fs::write(&path, std::fs::read(&index)?)?;
        let written = std::fs::metadata(&index)?.modified()?;
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(written)?;
        Ok((copy, path))
    }

    /// What `git args` prints about the folder now at `dir`, with the
    /// worktree's own index or `index`, reading `input`.
    async fn git(
        &self,
        dir: &Path,
        index: Option<&Path>,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, WorktreeError> {
        let action = args[0];
        let mut all: Vec<OsString> = vec!["--git-dir".into(), self.admin.clone().into()];
        all.extend(["--work-tree".into(), dir.into()]);
        // Neither a watcher's word for what changed nor the index's, and
        // every `skip-worktree` mark: in a sparse checkout git otherwise
        // leaves out that of a file on disk, but trusts its records.
        for setting in [
            "core.fsmonitor=false",
            "core.ignoreStat=false",
            "sparse.expectFilesOutsideOfPatterns=true",
        ] {
            all.extend(["-c".into(), setting.into()]);
        }
        all.push("--no-optional-locks".into());
        all.extend(args.iter().map(OsString::from));
        let mut command = command(dir, all, &[]);
        if let Some(index) = index {
            command.env("GIT_INDEX_FILE", index);
        }
        command
            .stdin(match input {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(WorktreeError::NoGit)?;
        if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
            // Git closing it early fails the command, which says why.
            let _ = stdin.write_all(input).await;
        }
        let output = child
            .wait_with_output()
            .await
            .map_err(WorktreeError::NoGit)?;
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if output.status.success() {
            return Ok(output.stdout);
        }
        Err(WorktreeError::Git {
            action: action.to_owned(),
            repository: dir.to_owned(),
            detail: stderr,
        })
    }
}

/// `args` for git, told that the repository is `git_dir`, which a setting of
/// the person's may keep it from finding in there itself.
fn in_git_dir(git_dir: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Vec<OsString> {
    let args = args.into_iter().map(|arg| arg.as_ref().to_owned());
    ["--git-dir".into(), git_dir.into()]
        .into_iter()
        .chain(args)
        .collect()
}

/// A file, or a submodule, git tracks.
struct IndexEntry<'a> {
    /// The letter `git ls-files -v` gives it, for how it is marked.
    tag: u8,
    /// Its mode, object, stage and path, as `git update-index --index-info`
    /// takes them.
    staged: &'a [u8],
    path: &'a [u8],
}

/// What `git ls-files -v -s -z` printed.
fn index_entries(printed: &[u8]) -> Result<Vec<IndexEntry<'_>>, Unfit> {
    records(printed)
        .map(|record| match record {
            [tag, b' ', staged @ ..] => {
                let tab = staged.iter().position(|byte| *byte == b'\t');
                let path = &staged[tab.ok_or_else(|| malformed("ls-files"))? + 1..];
                Ok(IndexEntry {
                    tag: *tag,
                    staged,
                    path,
                })
            }
            _ => Err(malformed("ls-files")),
        })
        .collect()
}

/// What `git status --porcelain=v2 -z` printed.
#[derive(Debug, Default)]
struct Status {
    changed: u64,
    untracked: u64,
    /// Each change and untracked file as git printed it, with the hashes of
    /// what is staged.
    entries: Vec<Vec<u8>>,
    /// The files those name.
    files: Vec<PathBuf>,
    /// The files and folders git ignores.
    ignored: HashSet<PathBuf>,
}

impl Status {
    fn parse(printed: &[u8]) -> Result<Self, Unfit> {
        let mut status = Self::default();
        let mut records = records(printed);
        while let Some(record) = records.next() {
            // The fields before a path that may hold spaces itself.
            let (fields, renamed) = match record.first() {
                Some(b'1') => (8, false),
                Some(b'2') => (9, true),
                Some(b'u') => (10, false),
                Some(b'?' | b'!') => (1, false),
                // A header, which only settings of the person's add.
                Some(b'#') => continue,
                _ => return Err(malformed("status")),
            };
            let path = record
                .splitn(fields + 1, |byte| *byte == b' ')
                .nth(fields)
                .ok_or_else(|| malformed("status"))?;
            let folder = path.strip_suffix(b"/");
            match (record[0], folder) {
                (b'!', _) => {
                    let ignored = os_path(folder.unwrap_or(path));
                    status.ignored.insert(ignored);
                    continue;
                }
                // Git goes into every untracked folder but a repository.
                (b'?', Some(folder)) => return Err(Unfit::HoldsRepository(os_path(folder))),
                (b'?', None) => status.untracked += 1,
                _ => status.changed += 1,
            }
            status.entries.push(record.to_vec());
            status.files.push(os_path(path));
            if renamed {
                let from = records.next().ok_or_else(|| malformed("status"))?;
                status.entries.push(from.to_vec());
                status.files.push(os_path(from));
            }
        }
        Ok(status)
    }
}

fn malformed(action: &str) -> Unfit {
    Unfit::Unreadable(format!("could not read what git {action} printed"))
}

/// The NUL-terminated records in `printed`.
fn records(printed: &[u8]) -> impl Iterator<Item = &[u8]> {
    printed
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
}

/// A path as git prints it.
#[cfg(unix)]
fn os_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn os_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

/// Adds one part to `digest`, so that no two lists of parts read the same.
fn add(digest: &mut Sha256, part: &[u8]) {
    digest.update((part.len() as u64).to_le_bytes());
    digest.update(part);
}

/// Adds the name, size and times of each of `files` in `dir`.
fn add_files(digest: &mut Sha256, dir: &Path, files: &[PathBuf]) {
    for file in files {
        add(digest, file.as_os_str().as_encoded_bytes());
        let Ok(metadata) = std::fs::symlink_metadata(dir.join(file)) else {
            add(digest, b"absent");
            continue;
        };
        add(digest, &metadata.len().to_le_bytes());
        let modified = metadata
            .modified()
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        add(digest, &modified.as_nanos().to_le_bytes());
        add(digest, &changed_at(&metadata));
    }
}

/// When a file last changed in any way, which a write that puts the old
/// time back can't hide.
#[cfg(unix)]
fn changed_at(metadata: &std::fs::Metadata) -> Vec<u8> {
    use std::os::unix::fs::MetadataExt as _;
    [metadata.ctime(), metadata.ctime_nsec()]
        .iter()
        .flat_map(|part| part.to_le_bytes())
        .collect()
}

#[cfg(not(unix))]
fn changed_at(_metadata: &std::fs::Metadata) -> Vec<u8> {
    Vec::new()
}

/// Every file in `dir` outside `ignored`, sorted, unless a folder there
/// holds a repository or can't be read.
async fn walk(dir: &Path, ignored: HashSet<PathBuf>) -> Result<Vec<PathBuf>, Unfit> {
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || walk_blocking(&dir, &ignored))
        .await
        .map_err(|error| Unfit::Unreadable(error.to_string()))?
}

fn walk_blocking(dir: &Path, ignored: &HashSet<PathBuf>) -> Result<Vec<PathBuf>, Unfit> {
    let mut files = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(inside) = pending.pop() {
        let at = dir.join(&inside);
        let read = || -> std::io::Result<Vec<(OsString, bool)>> {
            std::fs::read_dir(&at)?
                .map(|entry| {
                    let entry = entry?;
                    Ok((entry.file_name(), entry.file_type()?.is_dir()))
                })
                .collect()
        };
        let entries =
            read().map_err(|error| Unfit::Unreadable(format!("{}: {error}", at.display())))?;
        let has = |name: &str, dir: bool| entries.iter().any(|(n, d)| n == name && *d == dir);
        let top = inside.as_os_str().is_empty();
        // Its own `.git` file is the caller's to read.
        let checked_out = !top
            && entries
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(".git"));
        let bare = has("HEAD", /*dir*/ false)
            && has("objects", /*dir*/ true)
            && has("refs", /*dir*/ true);
        if checked_out || bare {
            return Err(Unfit::HoldsRepository(match top {
                true => PathBuf::from("."),
                false => inside,
            }));
        }
        for (name, is_dir) in entries {
            let path = inside.join(name);
            if ignored.contains(&path) {
                continue;
            }
            match is_dir {
                true => pending.push(path),
                false => files.push(path),
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The path in `modules`, where a repository keeps its submodules'
/// repositories by name, of one of those; `None` when there is none.
fn first_repository(modules: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut pending = vec![PathBuf::new()];
    while let Some(inside) = pending.pop() {
        let at = modules.join(&inside);
        if at.join("HEAD").exists() {
            return Ok(Some(inside));
        }
        let entries = match std::fs::read_dir(&at) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(inside.join(entry.file_name()));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "folder_tests.rs"]
mod tests;
