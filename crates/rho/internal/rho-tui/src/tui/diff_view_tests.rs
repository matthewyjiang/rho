use pretty_assertions::assert_eq;

use super::*;
use crate::tui::panels::tests::{assert_one_meaning_per_key, pressing};

fn changes(paths: &[&str]) -> DiffRead {
    changes_in(DiffSection::Unstaged, paths)
}

fn changes_in(section: DiffSection, paths: &[&str]) -> DiffRead {
    let file = |path: &&str| ChangedFile {
        section,
        change: FileChange::Modified,
        path: (*path).to_owned(),
        orig_path: None,
        stats: Some((1, 1)),
    };
    DiffRead::Files(Ok(WorktreeStatus {
        repo_root: "/repo".into(),
        files: paths.iter().map(file).collect(),
    }))
}

fn patch(view: &DiffView) -> DiffRead {
    DiffRead::Patch(view.selected_file().unwrap().clone(), Ok(Vec::new()))
}

// Covers: Enter, Esc and the arrows mean one thing each, before git answered,
// in the list and in the patch alone.
// Owner: Diff panel.
#[test]
fn each_key_has_one_meaning_in_every_state() {
    let view = DiffView::new("/repo".into());
    let mut view = assert_one_meaning_per_key(view, /*tabs*/ 3);
    view.take(changes(&["a", "b"]));
    let view = assert_one_meaning_per_key(view, /*tabs*/ 3);
    let view = pressing(view, KeyCode::Enter);
    assert!(view.alone);
    let view = assert_one_meaning_per_key(view, /*tabs*/ 3);
    assert!(!pressing(view, KeyCode::Esc).alone);
}

// Covers: a turn that edits or stages files while one is being read moves the selection
// to another file, closes its patch, or shows another file's patch under it.
// Owner: Diff panel; the PTY scenario can't time two reads against each other.
#[test]
fn a_new_read_keeps_the_open_file_while_it_is_still_changed() {
    let mut view = DiffView::new("/repo".into());
    view.take(changes(&["a", "c"]));
    let of_a = patch(&view);
    view.select_index(1);
    view.take(of_a);
    assert!(view.patch.is_none(), "the patch of a file left behind");

    view.take(patch(&view));
    view.alone = true;
    view.take(changes(&["a", "b", "c"]));
    let now = |view: &DiffView| {
        let path = view.selected_file().map(|file| file.path.clone());
        (path, view.alone, view.patch.is_some(), view.patch_stale)
    };
    assert_eq!(now(&view), (Some("c".into()), true, true, true));

    view.take(changes_in(DiffSection::Staged, &["a", "b", "c"]));
    assert_eq!(now(&view), (Some("c".into()), true, true, true), "staged");

    view.take(changes(&["a", "b"]));
    assert_eq!(now(&view), (Some("b".into()), false, false, true));
}
