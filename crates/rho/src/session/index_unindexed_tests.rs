use std::fs;

use super::{SavedFile, Unindexed};
use crate::session::{
    index::FileStamp,
    persistence::{test_transcript, workspace_key},
};

// Covers: after the index is lost, every list reads every transcript again
// until the first reconcile ends.
// Owner: session index list
#[test]
fn a_transcript_is_read_once_while_it_stays_the_same() {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("work");
    let relative = std::path::PathBuf::from("a.jsonl");
    let transcript = root.path().join(&relative);
    fs::write(&transcript, test_transcript(&cwd, "a", 1, &["hi"])).unwrap();
    let mut files = [SavedFile {
        key: (workspace_key(&cwd), "a".into()),
        relative,
        stamp: FileStamp(Some(1), Some(1)),
    }];
    let unindexed = Unindexed::default();
    let read = |files: &[SavedFile]| unindexed.read(root.path(), files)[0].is_some();

    let first = read(&files);
    fs::remove_file(&transcript).unwrap();
    let again = read(&files);
    files[0].stamp = FileStamp(Some(2), Some(1));
    let changed = read(&files);

    assert_eq!((first, again, changed), (true, true, false));
}
