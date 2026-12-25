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
//!
//! A folder that is no worktree itself may hold worktrees, of one repository
//! or several. It is read as one: each of them by the rules of a single one,
//! then every file outside them. Which it holds is only ever read from disk.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::{SystemTime, UNIX_EPOCH},
};

use rho_protocol::{WorktreeInFolderLoss, WorktreeLoss, WorktreeLossInFolder};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

use super::{
    answered, canonical, command, mounts, repository,
    scan::{scan, walk},
    succeeded, unowned, WorktreeError,
};

/// What a folder of the worktree directory is.
#[derive(Clone, Debug)]
pub(crate) enum Folder {
    /// A git worktree, and what it had checked out when last read: by
    /// [`identify`], then by each [`survey`].
    Worktree(Linked, Head),
    /// A folder that is no worktree, and holds at least one: these, by their
    /// place in it.
    Worktrees(Vec<InFolder>),
    /// No longer a git worktree: it has no `.git` file, or one naming a
    /// place that is gone.
    Leftover,
}

impl Folder {
    /// When the checkout of a worktree in it last moved.
    pub(crate) fn moved_at(&self) -> Option<SystemTime> {
        match self {
            Self::Worktree(linked, _) => linked.moved_at(),
            Self::Worktrees(worktrees) => worktrees
                .iter()
                .filter_map(|worktree| worktree.linked.moved_at())
                .max(),
            Self::Leftover => None,
        }
    }
}

/// A git worktree in a folder that is none itself.
#[derive(Clone, Debug)]
pub(crate) struct InFolder {
    /// Where it is, relative to the folder.
    pub(crate) place: PathBuf,
    pub(crate) linked: Linked,
    /// As [`Folder::Worktree`] has it.
    pub(crate) head: Head,
    /// The repository's main checkout, or its Git directory when bare.
    pub(crate) origin: PathBuf,
}

impl InFolder {
    pub(super) async fn read(place: PathBuf, linked: Linked) -> Result<Self, WorktreeError> {
        Ok(Self {
            head: linked.head().await?,
            origin: unowned::main_checkout(&linked.common).await?,
            place,
            linked,
        })
    }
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
    /// The worktree at this path inside it can't be, for a reason whose own
    /// paths are inside that worktree.
    InWorktree(PathBuf, Box<Unfit>),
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

/// What the folder at `dir`, canonical and in its place, is.
pub(crate) async fn identify(dir: &Path) -> Result<Folder, Unfit> {
    if let Some(admin) = admin_named_by(dir)? {
        let linked = linked(dir, admin, dir).await?;
        let head = linked.head().await?;
        return Ok(Folder::Worktree(linked, head));
    }
    // Once a worktree itself.
    if super::present(&dir.join(".git"))? {
        return Ok(Folder::Leftover);
    }
    // What it can't be deleted for is for the survey to say.
    let found = scan(dir, HashSet::new()).await;
    let mut worktrees = Vec::new();
    for (place, admin) in found.worktrees {
        let read = async {
            let linked = linked(&dir.join(&place), admin, dir).await?;
            Ok::<_, Unfit>(InFolder::read(place.clone(), linked).await?)
        };
        let read = read.await;
        worktrees.push(read.map_err(|unfit| Unfit::InWorktree(place, Box::new(unfit)))?);
    }
    Ok(match worktrees.is_empty() {
        true => Folder::Leftover,
        false => Folder::Worktrees(worktrees),
    })
}

/// The worktree at `dir`, in its place in the folder `holder` or that folder
/// itself, whose `.git` file names `admin`.
async fn linked(dir: &Path, admin: PathBuf, holder: &Path) -> Result<Linked, Unfit> {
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
    if checkout.root != dir || checkout.admin != admin || checkout.admin == checkout.common {
        return Err(Unfit::Unreadable("it is not a linked worktree".to_owned()));
    }
    if checkout.common.starts_with(holder) {
        return Err(Unfit::Unreadable(format!(
            "its repository, {}, is in the same folder",
            checkout.common.display()
        )));
    }
    Ok(Linked {
        admin,
        common: checkout.common,
    })
}

/// The canonical directory the `.git` file of `dir` names, `None` when it
/// has no such file or that directory is gone.
pub(super) fn admin_named_by(dir: &Path) -> Result<Option<PathBuf>, Unfit> {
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
            let (loss, seen, surveyed) = linked.survey(dir).await?;
            *head = surveyed;
            Ok(Survey {
                loss: loss.into(),
                seen,
            })
        }
        Folder::Worktrees(worktrees) => survey_worktrees(dir, worktrees).await,
        Folder::Leftover => {
            if admin_named_by(dir)?.is_some() {
                return Err(Unfit::Unreadable("it became a git worktree".to_owned()));
            }
            survey_leftover(dir).await
        }
    }
}

/// [`survey`] of a folder that holds `worktrees`. It is refused when it no
/// longer holds those alone: one more would go uncounted. Files where one was
/// whose repository is gone, or away, are counted by its place, since nobody
/// can bring it back.
async fn survey_worktrees(dir: &Path, worktrees: &mut [InFolder]) -> Result<Survey, Unfit> {
    let found = scan(dir, HashSet::new()).await;
    if let Some(unfit) = found.refused {
        return Err(unfit);
    }
    let known = worktrees
        .iter()
        .map(|worktree| (&worktree.place, &worktree.linked.admin));
    if !known.eq(found.worktrees.iter().map(|(place, admin)| (place, admin))) {
        return Err(Unfit::Unreadable(
            "a git worktree was added to it or taken from it meanwhile".to_owned(),
        ));
    }
    let mut digest = Sha256::new();
    add(&mut digest, b"worktrees");
    let mut losses = Vec::new();
    for worktree in worktrees {
        let InFolder {
            place,
            linked,
            head,
            ..
        } = worktree;
        let surveyed = linked.survey(&dir.join(&*place)).await;
        let (loss, seen, now) =
            surveyed.map_err(|unfit| Unfit::InWorktree(place.clone(), Box::new(unfit)))?;
        *head = now;
        add(&mut digest, place.as_os_str().as_encoded_bytes());
        add(&mut digest, linked.admin.as_os_str().as_encoded_bytes());
        add(&mut digest, seen.as_bytes());
        losses.push(WorktreeLossInFolder::new(place.clone(), loss));
    }
    let mut loose = found.files;
    // The deepest first: one may be in another.
    let mut lost = Vec::new();
    for place in found.lost.into_iter().rev() {
        let (there, others) = loose.into_iter().partition(|file| file.starts_with(&place));
        loose = others;
        lost.push((place, there));
    }
    lost.reverse();
    for (place, files) in lost {
        let files: Vec<PathBuf> = files;
        add(&mut digest, b"lost");
        add(&mut digest, place.as_os_str().as_encoded_bytes());
        add_files(&mut digest, dir, &files);
        let files = files.len() as u64;
        losses.push(WorktreeLossInFolder::new(
            place,
            WorktreeInFolderLoss::Leftover { files },
        ));
    }
    add(&mut digest, b"loose");
    add_files(&mut digest, dir, &loose);
    Ok(Survey {
        loss: WorktreeLoss::Worktrees {
            worktrees: losses,
            loose_files: loose.len() as u64,
        },
        seen: hex::encode(digest.finalize()),
    })
}

async fn survey_leftover(dir: &Path) -> Result<Survey, Unfit> {
    let found = scan(dir, HashSet::new()).await;
    if let Some(unfit) = found.refused {
        return Err(unfit);
    }
    if let Some((place, _)) = found.worktrees.into_iter().next() {
        return Err(Unfit::HoldsRepository(place));
    }
    let files = found.files;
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
    /// The worktree now at `dir`, if its repository has it at `below` in
    /// `root`, canonical, whether it is there or not.
    pub(super) fn left_at(dir: &Path, root: &Path, below: &Path) -> Result<Option<Self>, Unfit> {
        match admin_named_by(dir)? {
            Some(admin) => Self::of_place(admin, root, below),
            None => Ok(None),
        }
    }

    /// What the repository with the Git directory `common` keeps of a
    /// worktree at `below` in `root`, canonical, whether it is there or not.
    pub(super) fn kept_for(
        common: &Path,
        root: &Path,
        below: &Path,
    ) -> Result<Option<Self>, WorktreeError> {
        let worktrees = common.join("worktrees");
        let failed = |error| WorktreeError::Io {
            path: worktrees.clone(),
            error,
        };
        let entries = match std::fs::read_dir(&worktrees) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        for entry in entries {
            // Git takes one it can't read for none, too.
            let kept = canonical(&entry.map_err(failed)?.path())
                .map(|admin| Self::of_place(admin, root, below));
            if let Ok(Ok(Some(linked))) = kept {
                return Ok(Some(linked));
            }
        }
        Ok(None)
    }

    /// The worktree `admin` is of, if that is at `below` in `root`.
    fn of_place(admin: PathBuf, root: &Path, below: &Path) -> Result<Option<Self>, Unfit> {
        let read = |name: &str| {
            let file = admin.join(name);
            crate::git::read_small(&file)
                .map(|named| admin.join(named.trim_end_matches(['\r', '\n'])))
                .ok_or_else(|| Unfit::Unreadable(format!("could not read {}", file.display())))
        };
        // The path may be gone: only what is above it can be resolved.
        let named = read("gitdir")?;
        let mut above = named.parent();
        for part in below.components().rev() {
            above = above
                .filter(|at| at.file_name() == Some(part.as_os_str()))
                .and_then(Path::parent);
        }
        let above = above.and_then(|above| canonical(above).ok());
        if above.as_deref() != Some(root) {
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
    pub(crate) fn moved_at(&self) -> Option<SystemTime> {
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
        self.remove(path, &["--force"]).await
    }

    /// [`Self::forget`], also when it is locked.
    pub(super) async fn forget_locked(&self, path: &Path) -> Result<(), WorktreeError> {
        self.remove(path, &["--force", "--force"]).await
    }

    async fn remove(&self, path: &Path, force: &[&str]) -> Result<(), WorktreeError> {
        let remove = ["worktree", "remove"].iter().chain(force);
        let args = remove.map(OsStr::new).chain([path.as_os_str()]);
        succeeded(
            &self.common,
            "worktree remove",
            in_git_dir(&self.common, args),
        )
        .await
        .map(drop)
    }

    /// What deleting it, now at `dir`, loses, what stands for that as
    /// [`Survey::seen`] does, and the head it is of.
    async fn survey(&self, dir: &Path) -> Result<(WorktreeInFolderLoss, String, Head), Unfit> {
        self.refuse_submodules()?;
        self.refuse_own_refs().await?;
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
        let loss = WorktreeInFolderLoss::Worktree {
            changed: status.changed,
            untracked: status.untracked,
            commits,
        };
        Ok((loss, hex::encode(digest.finalize()), head))
    }

    /// Refuses a worktree with the repository of a submodule, which goes with
    /// it, and stays when the submodule is no longer checked out.
    pub(super) fn refuse_submodules(&self) -> Result<(), Unfit> {
        let modules = self.admin.join("modules");
        let first = first_repository(&modules);
        match first.map_err(|error| Unfit::Unreadable(format!("{}: {error}", modules.display())))? {
            Some(module) => Err(Unfit::HoldsRepository(module)),
            None => Ok(()),
        }
    }

    /// Refuses a worktree with refs of its own, whose commits no count shows.
    pub(super) async fn refuse_own_refs(&self) -> Result<(), Unfit> {
        let own = ["for-each-ref", "--format=%(refname)", "refs/worktree/"];
        let own = in_git_dir(&self.admin, own);
        let own = succeeded(&self.admin, "for-each-ref", own).await?;
        if !own.is_empty() {
            return Err(Unfit::Unreadable(format!(
                "only this worktree has {}, which would go with it; keep what you need with `git --git-dir {admin} branch <name> <ref>`, then delete each with `git --git-dir {admin} update-ref -d <ref>`",
                own.replace('\n', ", "),
                admin = self.admin.display()
            )));
        }
        Ok(())
    }

    /// Refuses a worktree in the middle of an operation that may hold commits
    /// or stashed changes nothing else does, such as those a rebase has yet
    /// to replay. Git names them in many places, so any such operation keeps
    /// the worktree, not only one known to hold some.
    pub(super) async fn refuse_unfinished(&self) -> Result<(), Unfit> {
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
    pub(super) async fn commits(&self, head: &Head) -> Result<u64, WorktreeError> {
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

    /// [`git_on`] with the worktree's own Git directory.
    async fn git(
        &self,
        dir: &Path,
        index: Option<&Path>,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, WorktreeError> {
        git_on(&self.admin, dir, index, args, input).await
    }
}

/// Whether `dir` holds nothing but files that `commit`, of the repository
/// with `git_dir`, has, as it has them. It may lack some.
pub(super) async fn lacks_only(
    git_dir: &Path,
    dir: &Path,
    commit: &str,
) -> Result<bool, WorktreeError> {
    let own = tempfile::tempdir().map_err(WorktreeError::NoGit)?;
    let index = own.path().join("index");
    let index = Some(index.as_path());
    git_on(git_dir, dir, index, &["read-tree", commit], None).await?;
    // What is there beside the commit's files is read from the disk: git says
    // nothing of files where a submodule goes.
    let listed = git_on(git_dir, dir, index, &["ls-files", "-z"], None).await?;
    let known: HashSet<PathBuf> = records(&listed)
        .map(os_path)
        .chain([PathBuf::from(".git")])
        .collect();
    let only_known = matches!(mounts::inside(dir), Ok(None))
        && walk(dir, HashSet::new())
            .await
            .is_ok_and(|files| files.iter().all(|file| known.contains(file)));
    if !only_known {
        return Ok(false);
    }
    let status = [
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=no",
        "--ignore-submodules=none",
        "--no-renames",
    ];
    let printed = git_on(git_dir, dir, index, &status, None).await?;
    // What is staged is this commit, which may not be the repository's
    // `HEAD`: only the second letter is of the files.
    let lacks_only = records(&printed)
        .all(|record| matches!(record, [b'1', b' ', _, b'D' | b'.', b' ', ..] | [b'#', ..]));
    Ok(lacks_only)
}

/// What `git args` prints about the folder now at `dir`, told that `git_dir`
/// is its Git directory, with the index there or `index`, reading `input`.
async fn git_on(
    git_dir: &Path,
    dir: &Path,
    index: Option<&Path>,
    args: &[&str],
    input: Option<&[u8]>,
) -> Result<Vec<u8>, WorktreeError> {
    let action = args[0];
    let mut all: Vec<OsString> = vec!["--git-dir".into(), git_dir.into()];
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

/// `args` for git, told that the repository is `git_dir`, which a setting of
/// the person's may keep it from finding in there itself.
pub(super) fn in_git_dir(
    git_dir: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Vec<OsString> {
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
