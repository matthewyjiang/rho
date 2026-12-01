use super::*;

/// The turns a rewind undoes, oldest first, combined: each path goes back to
/// what it held before the first of them changed it, where it still holds
/// what the last of them left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RewoundTurns {
    /// Each turn's checkpoint node, oldest first.
    turns: Vec<NodeId>,
    /// The node before the first turn, which the conversation returns to.
    before: NodeId,
    /// When the first turn's checkpoint was saved, in unix seconds.
    finalized_at: u64,
    /// Each path the turns captured, in path order.
    files: Vec<RewoundFile>,
    /// What the turns ran that a rewind does not undo, each once.
    limitations: Vec<UntrackedEffect>,
    /// How many later turns on the path took no checkpoint, as when capture
    /// paused, so what they wrote stays.
    uncaptured: usize,
}

/// A path of [`RewoundTurns`]: from before the first turn that captured it
/// to after the last.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RewoundFile {
    file: FileCheckpoint,
    /// Whether it changed between two of the turns, outside them: putting
    /// it back would undo that change too, so it is left, as a path changed
    /// since the last turn is.
    changed_between: bool,
}

impl RewoundTurns {
    /// Combines `first` with `later`, the checkpoints of the turns after it
    /// on one path of the conversation, oldest first, beside `uncaptured`
    /// turns on it that took none. `None` when `first` predates rewind
    /// boundaries, so there is no node to return to.
    pub(crate) fn combine(
        first: WorkspaceCheckpoint,
        later: Vec<WorkspaceCheckpoint>,
        uncaptured: usize,
    ) -> Option<Self> {
        let before = first.before_node_id?;
        let mut turns = vec![first.node_id];
        let mut limitations = first.limitations;
        let mut files: BTreeMap<PathBuf, RewoundFile> = first
            .files
            .into_iter()
            .map(|file| {
                let path = file.path.clone();
                let file = RewoundFile {
                    file,
                    changed_between: false,
                };
                (path, file)
            })
            .collect();
        for turn in later {
            turns.push(turn.node_id);
            for file in turn.files {
                let Some(earlier) = files.get_mut(&file.path) else {
                    let path = file.path.clone();
                    let file = RewoundFile {
                        file,
                        changed_between: false,
                    };
                    files.insert(path, file);
                    continue;
                };
                // A turn that could not capture the path leaves it
                // unsupported whatever the others captured.
                if earlier.file.unsupported() {
                    continue;
                }
                if file.unsupported() {
                    earlier.file = file;
                    continue;
                }
                earlier.changed_between |= earlier.file.expected_after != file.original.observed();
                earlier.file.expected_after = file.expected_after;
            }
            for limitation in turn.limitations {
                if !limitations.contains(&limitation) {
                    limitations.push(limitation);
                }
            }
        }
        Some(Self {
            turns,
            before,
            finalized_at: first.finalized_at,
            files: files.into_values().collect(),
            limitations,
            uncaptured,
        })
    }

    pub(crate) fn turns(&self) -> &[NodeId] {
        &self.turns
    }

    pub(crate) fn before(&self) -> &NodeId {
        &self.before
    }

    pub(crate) fn finalized_at(&self) -> u64 {
        self.finalized_at
    }

    /// Each path the turns captured, in path order.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|rewound| rewound.file.path.as_path())
    }
}

impl WorkspaceCheckpointStore {
    pub(crate) fn restore(
        &self,
        rewound: &RewoundTurns,
        current: &BTreeMap<PathBuf, ObservedFileState>,
        mut observe_fresh: impl FnMut(&Path) -> ObservedFileState,
        mut apply: impl FnMut(&FileCheckpoint, RestoreClassification) -> anyhow::Result<()>,
    ) -> RestoreAudit {
        let entries =
            rewound
                .files
                .iter()
                .map(|rewound| {
                    let file = &rewound.file;
                    let current = current.get(&file.path).cloned().unwrap_or(
                        ObservedFileState::Unsupported {
                            reason: UnsupportedPath::Unreadable,
                        },
                    );
                    let classification = classify_restore(rewound, &current);
                    let classification = if matches!(
                        classification,
                        RestoreClassification::Create
                            | RestoreClassification::Modify
                            | RestoreClassification::Delete
                    ) && observe_fresh(&file.path) != current
                    {
                        RestoreClassification::Conflict
                    } else {
                        classification
                    };
                    let result = match classification {
                        RestoreClassification::Create
                        | RestoreClassification::Modify
                        | RestoreClassification::Delete => apply(file, classification),
                        RestoreClassification::Conflict
                        | RestoreClassification::Unsupported
                        | RestoreClassification::Skipped => Ok(()),
                    };
                    RestoreAuditEntry {
                        path: file.path.clone(),
                        classification,
                        changed: result.is_ok()
                            && matches!(
                                classification,
                                RestoreClassification::Create
                                    | RestoreClassification::Modify
                                    | RestoreClassification::Delete
                            ),
                        error: result.err().map(|error| error.to_string()),
                    }
                })
                .collect();
        RestoreAudit {
            entries,
            limitations: rewound.limitations.clone(),
            uncaptured_turns: rewound.uncaptured,
        }
    }

    pub(crate) fn apply_restore(
        &self,
        file: &FileCheckpoint,
        classification: RestoreClassification,
    ) -> anyhow::Result<()> {
        match classification {
            RestoreClassification::Create | RestoreClassification::Modify => match &file.original {
                OriginalFileState::Regular(original) => atomic_restore_file(&file.path, original),
                _ => Err(anyhow::anyhow!("checkpoint has no captured file content")),
            },
            RestoreClassification::Delete => remove_captured_file(&file.path),
            RestoreClassification::Conflict
            | RestoreClassification::Unsupported
            | RestoreClassification::Skipped => {
                anyhow::bail!("restore classification is not a workspace mutation")
            }
        }
    }
}

/// One pure restore decision for a tracked path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestoreClassification {
    Create,
    Modify,
    Delete,
    Conflict,
    Unsupported,
    Skipped,
}

impl RestoreClassification {
    /// Whether a restore leaves the path as it is when it should not: one
    /// that changed since the turn, or that the checkpoint could not
    /// capture.
    pub(crate) fn leaves_path(self) -> bool {
        match self {
            Self::Conflict | Self::Unsupported => true,
            Self::Create | Self::Modify | Self::Delete | Self::Skipped => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RestorePlanEntry {
    pub(crate) path: PathBuf,
    pub(crate) classification: RestoreClassification,
    /// The per-file capture budget the file was over, which left it
    /// uncaptured.
    pub(crate) over_budget: Option<CheckpointFileBudgetExceeded>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RestorePlan {
    pub(crate) entries: Vec<RestorePlanEntry>,
    pub(crate) limitations: Vec<UntrackedEffect>,
    /// Later turns that took no checkpoint, whose writes stay.
    pub(crate) uncaptured_turns: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RestoreAuditEntry {
    pub(crate) path: PathBuf,
    pub(crate) classification: RestoreClassification,
    pub(crate) changed: bool,
    pub(crate) error: Option<String>,
}

/// What became of one audited path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuditResult<'entry> {
    /// Its restore, recreate, or delete was carried out.
    Written,
    /// It was left as it is.
    Left,
    /// Writing it failed, for this reason.
    Failed(&'entry str),
}

impl RestoreAuditEntry {
    /// What became of the path: a write's error wins over whether it changed.
    pub(crate) fn result(&self) -> AuditResult<'_> {
        match (&self.error, self.changed) {
            (Some(error), _) => AuditResult::Failed(error),
            (None, true) => AuditResult::Written,
            (None, false) => AuditResult::Left,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RestoreAudit {
    pub(crate) entries: Vec<RestoreAuditEntry>,
    pub(crate) limitations: Vec<UntrackedEffect>,
    /// Later turns that took no checkpoint, whose writes stayed.
    pub(crate) uncaptured_turns: usize,
}

fn atomic_restore_file(path: &Path, original: &CapturedRegularFile) -> anyhow::Result<()> {
    static NEXT_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let parent = path
        .parent()
        .context("checkpoint restore path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .context("checkpoint restore path has no file name")?
        .to_string_lossy();
    let temp_id = NEXT_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{file_name}.rho-rewind-{}-{temp_id}",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let result = (|| -> anyhow::Result<()> {
        let mut file = options.open(&temp)?;
        file.write_all(&original.bytes)?;
        apply_basic_metadata(&file, &original.metadata)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(not(windows))]
fn replace_file(source: &Path, target: &Path) -> std::io::Result<()> {
    fs::rename(source, target)
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;

    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let target = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING
                | windows_sys::Win32::Storage::FileSystem::MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn apply_basic_metadata(file: &File, metadata: &BasicFileMetadata) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(mode) = metadata.unix_mode {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        return Ok(());
    }
    let mut permissions = file.metadata()?.permissions();
    permissions.set_readonly(metadata.readonly);
    file.set_permissions(permissions)
}

fn remove_captured_file(path: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    anyhow::ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "restore target is no longer a regular file"
    );
    fs::remove_file(path)?;
    Ok(())
}

/// Builds a restore preview without reading or writing the workspace.
///
/// `current` must contain a freshly observed state for each authorized checkpoint path.
pub(crate) fn plan_restore(
    rewound: &RewoundTurns,
    current: &BTreeMap<PathBuf, ObservedFileState>,
) -> anyhow::Result<RestorePlan> {
    let entries = rewound
        .files
        .iter()
        .map(|rewound| {
            let file = &rewound.file;
            let current = current
                .get(&file.path)
                .with_context(|| format!("current state is missing for {}", file.path.display()))?;
            Ok(RestorePlanEntry {
                path: file.path.clone(),
                classification: classify_restore(rewound, current),
                over_budget: file.capture_budget_exceeded(),
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(RestorePlan {
        entries,
        limitations: rewound.limitations.clone(),
        uncaptured_turns: rewound.uncaptured,
    })
}

/// What restoring `rewound`'s path from `current` does.
fn classify_restore(rewound: &RewoundFile, current: &ObservedFileState) -> RestoreClassification {
    let file = &rewound.file;
    if file.unsupported() {
        return RestoreClassification::Unsupported;
    }
    // A previous attempt may have restored files before its durable conversation
    // commit failed. Matching the pre-image is safe to skip on that retry.
    if *current == file.original.observed() {
        return RestoreClassification::Skipped;
    }
    if rewound.changed_between || current != &file.expected_after {
        return RestoreClassification::Conflict;
    }

    match (&file.original, &file.expected_after) {
        (OriginalFileState::Absent, ObservedFileState::Regular { .. }) => {
            RestoreClassification::Delete
        }
        (OriginalFileState::Regular(_), ObservedFileState::Absent) => RestoreClassification::Create,
        (OriginalFileState::Regular(_), ObservedFileState::Regular { .. }) => {
            RestoreClassification::Modify
        }
        (OriginalFileState::Absent, ObservedFileState::Absent) => RestoreClassification::Skipped,
        (OriginalFileState::Unsupported { .. }, _) | (_, ObservedFileState::Unsupported { .. }) => {
            RestoreClassification::Unsupported
        }
    }
}
