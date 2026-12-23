use super::{SavedChoice, COPY_FILE};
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
        let refused = next.replace_folder(old.clone(), |name, bytes| {
            anyhow::ensure!(name != COPY_FILE, "interrupted before copy replacement");
            Ok(std::fs::write(dir.path().join(name), bytes)?)
        });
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
    }
}
