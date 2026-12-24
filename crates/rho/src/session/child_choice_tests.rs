use super::{SavedChoice, COPY_FILE, MARK_FILE};
use pretty_assertions::assert_eq;

// Covers: a crash after the new mark but before the new copy cannot turn a
// stale Bypass copy into the effective choice, or discard an override.
// Owner: external-runtime folder commit.
#[test]
fn an_interrupted_folder_save_keeps_the_previous_choice() {
    let bypass = SavedChoice::following(r#"{"permission_mode":"bypass"}"#.to_owned());
    let plan = SavedChoice {
        record: Some(r#"{"permission_mode":"plan"}"#.to_owned()),
        follows: false,
    };
    for (old, next) in [(&bypass, &plan), (&plan, &bypass)] {
        let dir = tempfile::tempdir().unwrap();
        old.save_folder(dir.path()).unwrap();
        let current = || SavedChoice::read_copy(dir.path()).unwrap().unwrap();
        let mark_only = |name: &str, bytes: &[u8]| -> anyhow::Result<()> {
            anyhow::ensure!(name != COPY_FILE, "interrupted before copy replacement");
            Ok(std::fs::write(dir.path().join(name), bytes)?)
        };
        let refused = next.replace_folder(current(), mark_only);
        assert!(refused.is_err());
        assert_eq!(
            SavedChoice::in_folder(dir.path()).unwrap().as_ref(),
            Some(old)
        );
        next.save_folder(dir.path()).unwrap();
        assert_eq!(
            SavedChoice::in_folder(dir.path()).unwrap().as_ref(),
            Some(next)
        );
        let toggled = SavedChoice {
            follows: !next.follows,
            ..next.clone()
        };
        toggled.replace_folder(current(), mark_only).unwrap();
        assert_eq!(SavedChoice::in_folder(dir.path()).unwrap(), Some(toggled));
    }
}

#[test]
fn older_edits_cannot_reinstate_a_previous_mark_and_a_mode_change_repairs_bad_files() {
    let dir = tempfile::tempdir().unwrap();
    let record = r#"{"permission_mode":"plan"}"#;
    let plan = SavedChoice {
        record: Some(record.into()),
        follows: false,
    };
    SavedChoice::following(record.into())
        .save_folder(dir.path())
        .unwrap();
    SavedChoice::following(r#"{"permission_mode":"bypass"}"#.into())
        .save_folder(dir.path())
        .unwrap();
    std::fs::write(dir.path().join(COPY_FILE), record).unwrap();
    assert_eq!(
        SavedChoice::in_folder(dir.path()).unwrap().as_ref(),
        Some(&plan)
    );
    for name in [MARK_FILE, COPY_FILE] {
        std::fs::write(dir.path().join(name), [0xff]).unwrap();
        assert!(SavedChoice::in_folder(dir.path()).is_err());
        plan.save_folder(dir.path()).unwrap();
        assert_eq!(
            SavedChoice::in_folder(dir.path()).unwrap().as_ref(),
            Some(&plan)
        );
    }
}
