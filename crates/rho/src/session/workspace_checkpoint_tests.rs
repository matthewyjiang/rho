use std::{collections::BTreeMap, fs, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_sdk::Revision;
use tempfile::TempDir;

use super::*;

fn checkpoint_store(session: &Session) -> anyhow::Result<WorkspaceCheckpointStore> {
    session
        .workspace_checkpoint_store()?
        .ok_or_else(|| anyhow::anyhow!("checkpoint store is unavailable"))
}

fn test_session() -> anyhow::Result<(TempDir, Session, PathBuf)> {
    let temp = tempfile::tempdir()?;
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace)?;
    let session = Session::create_in_root(&temp.path().join("sessions"), &workspace)?;
    Ok((temp, session, workspace))
}

fn summary(checkpoint: &WorkspaceCheckpoint) -> WorkspaceCheckpointSummary {
    WorkspaceCheckpointSummary {
        session_id: checkpoint.session_id.clone(),
        node_id: checkpoint.node_id.clone(),
        before_node_id: checkpoint.before_node_id.clone(),
        revision: checkpoint.revision,
        started_at: checkpoint.started_at,
        finalized_at: checkpoint.finalized_at,
        outcome: checkpoint.outcome,
        file_count: checkpoint.files.len(),
        limitations: checkpoint.limitations.clone(),
    }
}

// Covers: a torn final append must not hide earlier checkpoints or block the next append.
// Owner: session checkpoint persistence
#[test]
fn checkpoint_journal_persists_binary_state_and_recovers_a_torn_tail() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("binary.dat");
    fs::write(&path, [0, 0xff, 0x80, b'\n'])?;
    let store = checkpoint_store(&session)?;

    let first_node = NodeId::new();
    let mut open = store.open(first_node.clone())?;
    assert_eq!(open.capture_path(&path), CaptureDisposition::Captured);
    assert_eq!(
        open.capture_path(&path),
        CaptureDisposition::AlreadyCaptured
    );
    open.record_untracked_effect(UntrackedEffect {
        kind: UntrackedEffectKind::ShellCommand,
        source: "shell".to_string(),
    });
    fs::write(&path, [0xfe, 0, 0x81])?;
    let first = store.finalize(open, Revision::from_u64(4), CheckpointOutcome::Completed)?;

    let reopened = checkpoint_store(&session)?;
    let before_duplicate = fs::read(&store.journal_path)?;
    assert!(reopened
        .finalize(
            reopened.open(first_node.clone())?,
            Revision::from_u64(5),
            CheckpointOutcome::Completed,
        )
        .is_err());
    assert_eq!(fs::read(&store.journal_path)?, before_duplicate);
    assert_eq!(reopened.get(&first_node)?, Some(first.clone()));
    assert_eq!(
        reopened.observe_current(&first),
        first
            .files
            .iter()
            .map(|file| (file.path.clone(), file.expected_after.clone()))
            .collect()
    );
    let OriginalFileState::Regular(original) = &first.files[0].original else {
        panic!("binary file was not captured as a regular file");
    };
    assert_eq!(original.bytes, vec![0, 0xff, 0x80, b'\n']);
    assert_eq!(original.digest.0.len(), 64);

    OpenOptions::new()
        .append(true)
        .open(&store.journal_path)?
        .write_all(br#"{"version":1,"checkpoint":{"torn""#)?;
    assert_eq!(reopened.list()?, vec![summary(&first)]);
    OpenOptions::new()
        .append(true)
        .open(&store.journal_path)?
        .write_all(b"}\n")?;
    assert_eq!(reopened.list()?, vec![summary(&first)]);

    let second_path = workspace.join("created.txt");
    let second_node = NodeId::new();
    let mut second_open = reopened.open(second_node.clone())?;
    second_open.capture_path(&second_path);
    fs::write(&second_path, b"created")?;
    let second = reopened.finalize(
        second_open,
        Revision::from_u64(5),
        CheckpointOutcome::Cancelled,
    )?;
    assert_eq!(reopened.list()?, vec![summary(&first), summary(&second)]);
    assert_eq!(reopened.get(&first_node)?, Some(first));
    assert_eq!(reopened.get(&second_node)?, Some(second));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&store.checkpoint_dir)?.permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&store.journal_path)?.permissions().mode() & 0o777,
            0o600
        );
    }
    Ok(())
}

// Covers: future versions and duplicate nodes must never become truncatable torn tails.
// Owner: session checkpoint persistence
#[test]
fn checkpoint_journal_preserves_unknown_versions_and_duplicate_nodes() -> anyhow::Result<()> {
    for version in [CHECKPOINT_FORMAT_VERSION + 1, CHECKPOINT_FORMAT_VERSION] {
        let (_temp, session, workspace) = test_session()?;
        let path = workspace.join("tracked.txt");
        fs::write(&path, b"original")?;
        let store = checkpoint_store(&session)?;
        let mut open = store.open(NodeId::new())?;
        open.capture_path(&path);
        fs::write(&path, b"agent")?;
        let first = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;
        let mut invalid = serde_json::to_vec(&StoredCheckpointRecord {
            version,
            checkpoint: &first,
        })?;
        invalid.push(b'\n');
        OpenOptions::new()
            .append(true)
            .open(&store.journal_path)?
            .write_all(&invalid)?;
        let before_append = fs::read(&store.journal_path)?;

        assert!(store.list().is_err());
        assert!(store.get(&first.node_id).is_err());
        let mut next = store.open(NodeId::new())?;
        next.capture_path(&workspace.join("next.txt"));
        assert!(store
            .finalize(next, Revision::from_u64(2), CheckpointOutcome::Completed,)
            .is_err());
        assert_eq!(fs::read(&store.journal_path)?, before_append);
    }
    Ok(())
}

// Covers: list/append and selecting another checkpoint must not decode unrelated file bodies;
// the session quota must still charge their serialized bytes.
// Owner: session checkpoint persistence
#[test]
fn checkpoint_headers_skip_file_bodies_but_preserve_quota_accounting() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("tracked.txt");
    fs::write(&path, b"original")?;
    let mut store = checkpoint_store(&session)?;
    let mut open = store.open(NodeId::new())?;
    open.capture_path(&path);
    let first = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;

    let mut damaged = serde_json::to_value(StoredCheckpointRecord {
        version: CHECKPOINT_FORMAT_VERSION,
        checkpoint: &first,
    })?;
    damaged["checkpoint"]["files"][0]["original"]["bytes"] = "not base64!".into();
    let mut encoded = serde_json::to_vec(&damaged)?;
    encoded.push(b'\n');
    fs::write(&store.journal_path, &encoded)?;
    assert_eq!(store.list()?, vec![summary(&first)]);
    // A complete record with a valid header is corrupt, not a torn tail,
    // whether it is the last record or has another checkpoint after it.
    assert!(store.get(&first.node_id).is_err());

    let second_node = NodeId::new();
    let mut open = store.open(second_node.clone())?;
    open.capture_path(&path);
    let second = store.finalize(open, Revision::from_u64(2), CheckpointOutcome::Completed)?;
    assert_eq!(store.list()?, vec![summary(&first), summary(&second)]);
    assert_eq!(store.get(&second_node)?, Some(second));
    assert!(store.get(&first.node_id).is_err());

    let before_append = fs::read(&store.journal_path)?;
    let stored_bytes = u64::try_from(before_append.len())?;
    store.limits.max_session_bytes = stored_bytes;
    let error = store
        .finalize(
            store.open(NodeId::new())?,
            Revision::from_u64(3),
            CheckpointOutcome::Completed,
        )
        .unwrap_err()
        .downcast::<CheckpointAppendError>()?;
    let CheckpointAppendError::QuotaExceeded {
        asked,
        limit,
        turn_bytes,
    } = error
    else {
        panic!("expected typed quota error, got {error:?}");
    };
    assert_eq!((asked, limit), (stored_bytes + turn_bytes, stored_bytes));
    assert_eq!(fs::read(&store.journal_path)?, before_append);
    Ok(())
}

// Covers: torn bytes near the quota must not pause capture and prevent tail repair.
// Owner: session checkpoint persistence; exercises capture through durable append.
#[test]
fn torn_tail_does_not_consume_capture_budget() -> anyhow::Result<()> {
    for keep_valid_prefix in [false, true] {
        let (_temp, session, workspace) = test_session()?;
        let path = workspace.join("tracked.txt");
        let original = b"original";
        fs::write(&path, original)?;
        let mut store = checkpoint_store(&session)?;
        let mut open = store.open(NodeId::new())?;
        open.capture_path(&path);
        let first = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;
        let valid_prefix = if keep_valid_prefix {
            fs::read(&store.journal_path)?
        } else {
            Vec::new()
        };
        // Size the budget from an actual record and capture reservations. Use the
        // widest timestamps so the next append doesn't depend on the wall clock.
        let mut sized = first.clone();
        sized.started_at = u64::MAX;
        sized.finalized_at = u64::MAX;
        let turn_bytes = (budget::encode_record(&sized, 0, u64::MAX)?.len() as u64).max(
            2 * budget::entry_bytes(&path) + budget::encoded_content_bytes(original.len() as u64),
        );
        store.limits.max_session_bytes = valid_prefix.len() as u64 + turn_bytes;
        let mut damaged = valid_prefix.clone();
        damaged.extend_from_slice(br#"{"version":1,"checkpoint":"#);
        damaged.resize(usize::try_from(store.limits.max_session_bytes)?, b'x');
        fs::write(&store.journal_path, &damaged)?;

        let mut next_open = store.open(NodeId::new())?;
        assert_eq!(next_open.capture_path(&path), CaptureDisposition::Captured);
        let next = store.finalize(
            next_open,
            Revision::from_u64(2),
            CheckpointOutcome::Completed,
        )?;
        let mut repaired = valid_prefix;
        repaired.extend(budget::encode_record(&next, 0, u64::MAX)?);
        assert_eq!(fs::read(&store.journal_path)?, repaired);
        let mut expected = Vec::new();
        if keep_valid_prefix {
            expected.push(summary(&first));
        }
        expected.push(summary(&next));
        assert_eq!(store.list()?, expected);
        assert_eq!(store.get(&next.node_id)?, Some(next));
    }
    Ok(())
}

fn metadata() -> BasicFileMetadata {
    BasicFileMetadata {
        readonly: false,
        unix_mode: None,
    }
}

fn captured(bytes: &[u8]) -> OriginalFileState {
    OriginalFileState::Regular(CapturedRegularFile {
        bytes: bytes.to_vec(),
        metadata: metadata(),
        digest: FileDigest::for_bytes(bytes),
    })
}

/// `checkpoint` as the one turn a rewind undoes.
fn one(checkpoint: &WorkspaceCheckpoint) -> RewoundTurns {
    let mut checkpoint = checkpoint.clone();
    checkpoint
        .before_node_id
        .get_or_insert_with(|| NodeId::from_string("before").unwrap());
    RewoundTurns::combine(checkpoint, Vec::new(), /*uncaptured*/ 0).unwrap()
}

fn observed(bytes: &[u8]) -> ObservedFileState {
    ObservedFileState::Regular {
        digest: FileDigest::for_bytes(bytes),
        size: bytes.len() as u64,
        metadata: metadata(),
    }
}

// Covers: rewinding a turn with the turns after it puts each path back to
// what it held before the first of them changed it, where it holds what the
// last left; a path changed between two of them, outside them, or that one
// of them could not capture, is left; each untracked effect is told once.
// Owner: pure workspace restore policy
#[test]
fn rewinding_later_turns_too_restores_each_path_from_its_first_turn() -> anyhow::Result<()> {
    let file = |name: &str, original: OriginalFileState, after: ObservedFileState| FileCheckpoint {
        path: PathBuf::from(name),
        original,
        expected_after: after,
    };
    let effect = |source: &str| UntrackedEffect {
        kind: UntrackedEffectKind::ShellCommand,
        source: source.into(),
    };
    let turn = |node: &str, files: Vec<FileCheckpoint>, limitations| WorkspaceCheckpoint {
        session_id: rho_sdk::SessionId::from_string("session").unwrap(),
        node_id: NodeId::from_string(node).unwrap(),
        before_node_id: Some(NodeId::from_string("before").unwrap()),
        revision: Revision::from_u64(1),
        started_at: 1,
        finalized_at: 2,
        outcome: CheckpointOutcome::Completed,
        files,
        limitations,
    };
    let symlink = || OriginalFileState::Unsupported {
        reason: UnsupportedPath::Symlink,
    };
    let first = turn(
        "first",
        vec![
            file("both", captured(b"v0"), observed(b"v1")),
            file("first only", captured(b"v0"), observed(b"v1")),
            file("gap", captured(b"v0"), observed(b"v1")),
            file("later uncaptured", captured(b"v0"), observed(b"v1")),
        ],
        vec![effect("bash")],
    );
    let second = turn(
        "second",
        vec![
            file("both", captured(b"v1"), observed(b"v2")),
            // Someone wrote it between the turns.
            file("gap", captured(b"edited"), observed(b"v2")),
            file("later uncaptured", symlink(), observed(b"v2")),
            file("second only", OriginalFileState::Absent, observed(b"new")),
        ],
        vec![effect("bash"), effect("make")],
    );
    let current = BTreeMap::from([
        (PathBuf::from("both"), observed(b"v2")),
        (PathBuf::from("first only"), observed(b"v1")),
        (PathBuf::from("gap"), observed(b"v2")),
        (PathBuf::from("later uncaptured"), observed(b"v2")),
        (PathBuf::from("second only"), observed(b"new")),
    ]);

    let rewound = RewoundTurns::combine(first, vec![second], /*uncaptured*/ 0).unwrap();
    let plan = plan_restore(&rewound, &current)?;
    // What a restore writes back, path by path.
    let (_temp, session, _workspace) = test_session()?;
    let mut written = Vec::new();
    checkpoint_store(&session)?.restore(
        &rewound,
        &current,
        |path| current[path].clone(),
        |file, _| {
            written.push((
                file.path.to_string_lossy().into_owned(),
                file.original.clone(),
            ));
            Ok(())
        },
    );
    let classes = plan
        .entries
        .iter()
        .map(|entry| {
            (
                entry.path.to_string_lossy().into_owned(),
                entry.classification,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        (
            rewound
                .turns()
                .iter()
                .map(NodeId::as_str)
                .collect::<Vec<_>>(),
            classes,
            written,
            plan.limitations,
        ),
        (
            vec!["first", "second"],
            vec![
                ("both".into(), RestoreClassification::Modify),
                ("first only".into(), RestoreClassification::Modify),
                ("gap".into(), RestoreClassification::Conflict),
                (
                    "later uncaptured".into(),
                    RestoreClassification::Unsupported
                ),
                ("second only".into(), RestoreClassification::Delete),
            ],
            vec![
                ("both".into(), captured(b"v0")),
                ("first only".into(), captured(b"v0")),
                ("second only".into(), OriginalFileState::Absent),
            ],
            vec![effect("bash"), effect("make")],
        )
    );
    Ok(())
}

// Covers: preview must classify each safe restore action and refuse external
// changes, naming the capture budget a file was over.
// Owner: pure workspace restore policy
#[test]
fn restore_plan_classifies_actions_conflicts_unsupported_and_binary_state() -> anyhow::Result<()> {
    struct Case {
        name: &'static str,
        original: OriginalFileState,
        expected: ObservedFileState,
        current: ObservedFileState,
        classification: RestoreClassification,
        over_budget: Option<CheckpointFileBudgetExceeded>,
    }

    let cases = [
        Case {
            name: "create",
            original: captured(&[0, 0xff]),
            expected: ObservedFileState::Absent,
            current: ObservedFileState::Absent,
            classification: RestoreClassification::Create,
            over_budget: None,
        },
        Case {
            name: "modify binary",
            original: captured(&[0, 0xff, 0x80]),
            expected: observed(&[0xfe, 0, 0x81]),
            current: observed(&[0xfe, 0, 0x81]),
            classification: RestoreClassification::Modify,
            over_budget: None,
        },
        Case {
            name: "delete",
            original: OriginalFileState::Absent,
            expected: observed(b"new"),
            current: observed(b"new"),
            classification: RestoreClassification::Delete,
            over_budget: None,
        },
        Case {
            name: "conflict",
            original: captured(b"before"),
            expected: observed(b"agent"),
            current: observed(b"external"),
            classification: RestoreClassification::Conflict,
            over_budget: None,
        },
        Case {
            name: "unsupported",
            original: OriginalFileState::Unsupported {
                reason: UnsupportedPath::Symlink,
            },
            expected: ObservedFileState::Unsupported {
                reason: UnsupportedPath::Symlink,
            },
            current: ObservedFileState::Unsupported {
                reason: UnsupportedPath::Symlink,
            },
            classification: RestoreClassification::Unsupported,
            over_budget: None,
        },
        Case {
            name: "skipped",
            original: captured(b"unchanged"),
            expected: observed(b"unchanged"),
            current: observed(b"unchanged"),
            classification: RestoreClassification::Skipped,
            over_budget: None,
        },
        Case {
            name: "too large",
            original: OriginalFileState::Unsupported {
                reason: UnsupportedPath::TooLarge { size: 9, limit: 4 },
            },
            expected: observed(b"agent"),
            current: observed(b"agent"),
            classification: RestoreClassification::Unsupported,
            over_budget: Some(CheckpointFileBudgetExceeded { asked: 9, limit: 4 }),
        },
    ];

    let files = cases
        .iter()
        .map(|case| FileCheckpoint {
            path: PathBuf::from(case.name),
            original: case.original.clone(),
            expected_after: case.expected.clone(),
        })
        .collect::<Vec<_>>();
    let current = cases
        .iter()
        .map(|case| (PathBuf::from(case.name), case.current.clone()))
        .collect::<BTreeMap<_, _>>();
    let limitation = UntrackedEffect {
        kind: UntrackedEffectKind::UntrackedMutatingTool,
        source: "third-party tool".to_string(),
    };
    let checkpoint = WorkspaceCheckpoint {
        session_id: rho_sdk::SessionId::from_string("session")?,
        node_id: NodeId::from_string("node")?,
        before_node_id: None,
        revision: Revision::from_u64(9),
        started_at: 1,
        finalized_at: 2,
        outcome: CheckpointOutcome::Failed,
        files,
        limitations: vec![limitation.clone()],
    };

    let plan = plan_restore(&one(&checkpoint), &current)?;
    let mut expected = cases
        .iter()
        .map(|case| RestorePlanEntry {
            path: PathBuf::from(case.name),
            classification: case.classification,
            over_budget: case.over_budget,
        })
        .collect::<Vec<_>>();
    // A plan lists its paths in path order.
    expected.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(plan.entries, expected);
    assert_eq!(plan.limitations, vec![limitation]);
    Ok(())
}

// Covers: restore applies create/modify/delete actions and leaves a concurrent edit unchanged.
// Owner: session checkpoint restore executor
#[test]
fn restore_applies_safe_actions_and_audits_conflicts() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let created_before_turn = workspace.join("created-before.txt");
    let modified = workspace.join("modified.bin");
    let deleted_before_turn = workspace.join("deleted-before.txt");
    let conflicted = workspace.join("conflicted.txt");
    fs::write(&created_before_turn, b"original")?;
    fs::write(&modified, [0, 0xff, 0x80])?;
    fs::write(&conflicted, b"original")?;

    let store = checkpoint_store(&session)?;
    let mut open = store.open(NodeId::new())?;
    for path in [
        &created_before_turn,
        &modified,
        &deleted_before_turn,
        &conflicted,
    ] {
        assert_eq!(open.capture_path(path), CaptureDisposition::Captured);
    }
    fs::remove_file(&created_before_turn)?;
    fs::write(&modified, [0xfe, 0, 0x81])?;
    fs::write(&deleted_before_turn, b"agent-created")?;
    fs::write(&conflicted, b"agent-change")?;
    let checkpoint = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;

    fs::write(&conflicted, b"external-change")?;
    let _reader = fs::File::open(&modified)?;
    let current = store.observe_current(&checkpoint);
    let audit = store.restore(
        &one(&checkpoint),
        &current,
        |path| store.observe_path(path),
        |file, classification| store.apply_restore(file, classification),
    );

    assert_eq!(fs::read(&created_before_turn)?, b"original");
    assert_eq!(fs::read(&modified)?, [0, 0xff, 0x80], "{:?}", audit.entries);
    assert!(!deleted_before_turn.exists());
    assert_eq!(fs::read(&conflicted)?, b"external-change");
    assert_eq!(
        audit
            .entries
            .iter()
            .map(|entry| (entry.classification, entry.changed, entry.error.is_some()))
            .collect::<Vec<_>>(),
        vec![
            (RestoreClassification::Conflict, false, false),
            (RestoreClassification::Create, true, false),
            (RestoreClassification::Delete, true, false),
            (RestoreClassification::Modify, true, false),
        ]
    );
    Ok(())
}

// Covers: restoring a deleted file must recreate its missing parent directory.
// Owner: session checkpoint restore executor
#[test]
fn restore_recreates_missing_parent_directory() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("removed-parent").join("tracked.txt");
    fs::create_dir(path.parent().expect("test path must have a parent"))?;
    fs::write(&path, b"original")?;
    let store = checkpoint_store(&session)?;
    let mut open = store.open(NodeId::new())?;
    open.capture_path(&path);
    fs::remove_dir_all(path.parent().expect("test path must have a parent"))?;
    let checkpoint = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;
    let current = store.observe_current(&checkpoint);

    let audit = store.restore(
        &one(&checkpoint),
        &current,
        |path| store.observe_path(path),
        |file, classification| store.apply_restore(file, classification),
    );

    assert_eq!(fs::read(&path)?, b"original");
    assert_eq!(
        audit.entries,
        vec![RestoreAuditEntry {
            path,
            classification: RestoreClassification::Create,
            changed: true,
            error: None,
        }]
    );
    Ok(())
}

// Covers: a path changed after preview must become a conflict before the restore write.
// Owner: session checkpoint restore executor
#[test]
fn restore_rechecks_state_after_preview() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("raced.txt");
    fs::write(&path, b"original")?;
    let store = checkpoint_store(&session)?;
    let mut open = store.open(NodeId::new())?;
    open.capture_path(&path);
    fs::write(&path, b"agent-change")?;
    let checkpoint = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;
    let previewed = store.observe_current(&checkpoint);

    fs::write(&path, b"changed-after-preview")?;
    let audit = store.restore(
        &one(&checkpoint),
        &previewed,
        |path| store.observe_path(path),
        |file, classification| store.apply_restore(file, classification),
    );

    assert_eq!(fs::read(&path)?, b"changed-after-preview");
    assert_eq!(
        audit.entries,
        vec![RestoreAuditEntry {
            path,
            classification: RestoreClassification::Conflict,
            changed: false,
            error: None,
        }]
    );
    Ok(())
}

// Covers: a symlink that replaces a restore target must not redirect writes outside the target path.
// Owner: OS checkpoint restore boundary
#[cfg(unix)]
#[test]
fn restore_does_not_follow_a_replacement_symlink() -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;

    let (_temp, session, workspace) = test_session()?;
    let target = workspace.join("target.txt");
    let outside = workspace.parent().unwrap().join("outside.txt");
    fs::write(&target, b"original")?;
    fs::write(&outside, b"outside")?;
    let store = checkpoint_store(&session)?;
    let mut open = store.open(NodeId::new())?;
    open.capture_path(&target);
    fs::write(&target, b"agent-change")?;
    let checkpoint = store.finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)?;

    fs::remove_file(&target)?;
    symlink(&outside, &target)?;
    let current = store.observe_current(&checkpoint);
    let audit = store.restore(
        &one(&checkpoint),
        &current,
        |path| store.observe_path(path),
        |file, classification| store.apply_restore(file, classification),
    );

    assert_eq!(fs::read(&outside)?, b"outside");
    assert_eq!(fs::read_link(&target)?, outside);
    assert_eq!(
        audit.entries,
        vec![RestoreAuditEntry {
            path: target,
            classification: RestoreClassification::Conflict,
            changed: false,
            error: None,
        }]
    );
    Ok(())
}

// Covers: the tool observer captures one turn and finalizes it against its session node.
// Owner: interactive workspace checkpoint lifecycle
#[tokio::test]
async fn tracker_captures_native_mutations_for_the_active_turn() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("tracked.txt");
    fs::write(&path, b"before")?;
    let baseline = rho_sdk::SessionSnapshot::new(
        rho_sdk::SessionId::from_string(session.id.clone())?,
        Revision::from_u64(1),
        Vec::new(),
        rho_sdk::model::ModelIdentity::new("provider", "api", "model"),
        rho_sdk::CompactionState::default(),
    );
    session.save_snapshot(&baseline, &[])?;
    let before_node_id = session.active_checkpoint_target()?.map(|(id, _)| id);
    let tracker = WorkspaceCheckpointTracker::new(true);
    tracker.begin_turn(Some(&session))?;
    // A save inside the turn must not move its rewind conversation boundary.
    let intermediate = rho_sdk::SessionSnapshot::new(
        baseline.session_id().clone(),
        Revision::from_u64(2),
        vec![rho_sdk::model::Message::user_text("turn prompt")],
        baseline.provider().clone(),
        rho_sdk::CompactionState::default(),
    );
    session.save_snapshot(&intermediate, intermediate.history())?;
    rho_tools::WorkspaceMutationObserver::before_mutation(&tracker, &[path.as_path()])
        .await
        .map_err(anyhow::Error::msg)?;
    fs::write(&path, b"after")?;
    rho_tools::WorkspaceMutationObserver::after_mutation(&tracker, &[path.as_path()])
        .await
        .map_err(anyhow::Error::msg)?;
    rho_tools::WorkspaceMutationObserver::mark_untracked_effect(
        &tracker,
        rho_tools::UntrackedWorkspaceEffect::ShellCommand,
        "bash",
    );
    let node_id = NodeId::new();
    tracker.finalize_turn(
        node_id.clone(),
        Revision::from_u64(3),
        CheckpointOutcome::Cancelled,
    )?;

    let checkpoint = checkpoint_store(&session)?
        .get(&node_id)?
        .expect("checkpoint should be durable");
    assert_eq!(checkpoint.before_node_id, before_node_id);
    assert_eq!(checkpoint.outcome, CheckpointOutcome::Cancelled);
    assert_eq!(checkpoint.files.len(), 1);
    assert_eq!(
        checkpoint.limitations,
        vec![UntrackedEffect {
            kind: UntrackedEffectKind::ShellCommand,
            source: "bash".into(),
        }]
    );
    Ok(())
}

// Covers: enabling checkpoints for a legacy flat session must not block the provider turn.
// Owner: interactive checkpoint lifecycle
#[test]
fn legacy_flat_session_skips_checkpoint_tracking() -> anyhow::Result<()> {
    let (temp, session, _workspace) = test_session()?;
    let mut legacy = session;
    legacy.path = temp.path().join("1_legacy.jsonl");
    fs::write(&legacy.path, b"")?;
    let tracker = WorkspaceCheckpointTracker::new(true);

    tracker.begin_turn(Some(&legacy))?;

    assert_eq!(
        tracker.finalize_turn(
            NodeId::new(),
            Revision::from_u64(1),
            CheckpointOutcome::Completed,
        )?,
        None
    );
    Ok(())
}

// Covers: an external edit after the last native mutation must not become expected agent state.
// Owner: interactive checkpoint lifecycle
#[tokio::test]
async fn tracker_records_expected_state_after_each_native_mutation() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("tracked.txt");
    fs::write(&path, b"original")?;
    let tracker = WorkspaceCheckpointTracker::new(true);
    tracker.begin_turn(Some(&session))?;
    rho_tools::WorkspaceMutationObserver::before_mutation(&tracker, &[path.as_path()])
        .await
        .map_err(anyhow::Error::msg)?;
    fs::write(&path, b"agent")?;
    rho_tools::WorkspaceMutationObserver::after_mutation(&tracker, &[path.as_path()])
        .await
        .map_err(anyhow::Error::msg)?;
    let expected_after = observe_path(&path, DEFAULT_MAX_CHECKPOINT_FILE_BYTES);
    fs::write(&path, b"external")?;

    let checkpoint = tracker
        .finalize_turn(
            NodeId::new(),
            Revision::from_u64(1),
            CheckpointOutcome::Completed,
        )?
        .expect("checkpoint should be finalized");

    assert_eq!(checkpoint.files[0].expected_after, expected_after);
    assert_eq!(
        plan_restore(
            &one(&checkpoint),
            &BTreeMap::from([(
                path.clone(),
                observe_path(&path, DEFAULT_MAX_CHECKPOINT_FILE_BYTES),
            )]),
        )?
        .entries[0]
            .classification,
        RestoreClassification::Conflict
    );
    Ok(())
}

// Covers: oversized source files and a full session store must not bypass storage bounds.
// Owner: session checkpoint storage policy
#[test]
fn capture_limit_marks_files_unsupported_and_quota_rejects_append() -> anyhow::Result<()> {
    let (_temp, session, workspace) = test_session()?;
    let path = workspace.join("large.bin");
    fs::write(&path, b"1234")?;
    let limits = CheckpointLimits {
        max_file_bytes: 3,
        max_session_bytes: 1,
    };
    let store = session
        .workspace_checkpoint_store_with_limits(limits)?
        .ok_or_else(|| anyhow::anyhow!("checkpoint store is unavailable"))?;
    let mut open = store.open(NodeId::new())?;
    open.capture_path(&path);
    fs::write(&path, b"12")?;

    let error = store
        .finalize(open, Revision::from_u64(1), CheckpointOutcome::Completed)
        .unwrap_err()
        .downcast::<CheckpointAppendError>()?;
    let CheckpointAppendError::QuotaExceeded {
        asked,
        limit,
        turn_bytes,
    } = error
    else {
        panic!("expected typed quota error, got {error:?}");
    };
    assert_eq!((limit, asked), (limits.max_session_bytes, turn_bytes));
    assert!(asked > limit);
    assert_eq!(store.list()?, Vec::<WorkspaceCheckpointSummary>::new());

    let original = capture_original(&path, 1);
    assert_eq!(
        original,
        OriginalFileState::Unsupported {
            reason: UnsupportedPath::TooLarge { size: 2, limit: 1 }
        }
    );
    Ok(())
}
