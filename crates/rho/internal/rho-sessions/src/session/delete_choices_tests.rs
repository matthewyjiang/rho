use std::path::Path;

use pretty_assertions::assert_eq;
use rho_providers::model::ModelIdentity;
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};

use crate::session::{
    child_choice::SavedChoice, delete::delete_targets_in_roots, persistence::ResolvedSession,
    DeleteOptions, Session, SessionOrigin, SessionProvenance, SessionTarget,
};

fn save(root: &Path, cwd: &Path, id: &str, starter: Option<&str>, choice: &SavedChoice) -> Session {
    let session = Session::create_with_id_in_root(
        root,
        cwd,
        id,
        None,
        SessionProvenance {
            origin: SessionOrigin::Daemon,
            parent: None,
            started_by: starter.map(str::to_owned),
        },
    )
    .unwrap();
    let snapshot = SessionSnapshot::new(
        SessionId::from_string(id.to_owned()).unwrap(),
        Revision::from_u64(1),
        Vec::new(),
        ModelIdentity::new("provider", "api", "model"),
        CompactionState::default(),
    );
    session
        .save_snapshot(&choice.decorate(snapshot), &[])
        .unwrap();
    session
}

// Covers: deleting two starters together must preserve the source, not an
// intermediate's stale copy. An unknown record must still fail closed.
// Owner: session store deletion
#[test]
fn batch_preserves_the_whole_source_across_workspaces() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("sessions");
    let cwd = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let raw = r#"{"future_setting":true}"#;
    let source = SavedChoice {
        record: Some(raw.into()),
        follows: false,
    };
    save(&root, cwd.path(), "lead", None, &source);
    save(
        &root,
        cwd.path(),
        "middle",
        Some("lead"),
        &SavedChoice::following("{}".into()),
    );
    let worker = save(
        &root,
        other.path(),
        "worker",
        Some("middle"),
        &SavedChoice::default(),
    );
    let child = ResolvedSession {
        cwd: other.path().into(),
        path: worker.path().into(),
        id: "worker".into(),
    };
    drop(worker);
    let batch = delete_targets_in_roots(
        &root,
        &home.path().join("subagents"),
        &[
            SessionTarget::new("lead", cwd.path()),
            SessionTarget::new("middle", cwd.path()),
        ],
        &DeleteOptions::default(),
    )
    .unwrap();
    assert_eq!(batch.failures, Vec::new());
    assert_eq!(batch.deleted.len(), 2);
    assert_eq!(
        SavedChoice::read(&child, home.path()).unwrap(),
        SavedChoice::following(raw.into())
    );
}

// Covers: an interrupted first save leaves no snapshot to settle into.
// Owner: session store delete preflight, before daemon teardown.
#[test]
fn preflight_refuses_a_header_only_follower_needing_a_copy() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("sessions");
    let cwd = tempfile::tempdir().unwrap();
    save(
        &root,
        cwd.path(),
        "lead",
        None,
        &SavedChoice {
            record: Some(r#"{"permission_mode":"plan"}"#.into()),
            follows: false,
        },
    );
    Session::create_with_id_in_root(
        &root,
        cwd.path(),
        "worker",
        None,
        SessionProvenance {
            origin: SessionOrigin::Daemon,
            parent: None,
            started_by: Some("lead".into()),
        },
    )
    .unwrap();
    let result = super::super::check_target_in_roots(
        &root,
        &home.path().join("subagents"),
        &SessionTarget::new("lead", cwd.path()),
        &DeleteOptions::default(),
        &[],
    );
    assert!(result.is_err());
}

// Covers: even a shared open in this process must veto a stale copy, but
// need not close when its saved fallback is already current and readable.
// Owner: session store deletion
#[test]
fn held_follower_can_only_keep_a_current_readable_copy() {
    let unknown = r#"{"future_setting":true}"#;
    for (source, copy, refused) in [
        ("{}", unknown, true),
        (unknown, unknown, true),
        ("{}", "{}", false),
    ] {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("sessions");
        let cwd = tempfile::tempdir().unwrap();
        let lead = save(
            &root,
            cwd.path(),
            "lead",
            None,
            &SavedChoice {
                record: Some(source.into()),
                follows: false,
            },
        );
        let path = lead.path().to_owned();
        drop(lead);
        let child = save(
            &root,
            cwd.path(),
            "worker",
            Some("lead"),
            &SavedChoice::following(copy.into()),
        );
        let before = std::fs::read(child.path()).unwrap();
        let preflight = super::super::check_target_in_roots(
            &root,
            &home.path().join("subagents"),
            &SessionTarget::new("lead", cwd.path()),
            &DeleteOptions::default(),
            &[],
        );
        assert_eq!(
            preflight.is_err_and(|error| super::super::is_in_use(&error)),
            refused
        );
        assert_eq!(std::fs::read(child.path()).unwrap(), before);
        let batch = delete_targets_in_roots(
            &root,
            &home.path().join("subagents"),
            &[SessionTarget::new("lead", cwd.path())],
            &DeleteOptions::default(),
        )
        .unwrap();
        assert_eq!(!batch.failures.is_empty(), refused);
        assert_eq!(path.exists(), refused);
        assert_eq!(std::fs::read(child.path()).unwrap(), before);
    }
}
