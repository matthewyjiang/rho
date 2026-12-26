use std::fs;

use pretty_assertions::assert_eq;

use super::*;

/// `text` as a whole-file save brings it.
fn text(text: &str) -> Replacement {
    Replacement::Edited(EditedHooks {
        text: text.to_owned(),
        written: std::collections::BTreeSet::new(),
    })
}

/// Replaces what `target` holds, as a client that has just read it.
async fn edit(
    store: &HooksStore,
    target: &HooksTarget,
    replacement: Replacement,
) -> Result<(), ErrorCode> {
    let read = store.snapshot(target).unwrap().revision;
    store
        .edit(target, &read, |_| Ok(replacement))
        .await
        .map(drop)
        .map_err(|error| error.error_code().unwrap())
}

// Covers: what an editor saves between rho's read of the hooks and its write
// stays, and the client is told of a conflict.
// Owner: hooks files.
#[tokio::test]
async fn an_edit_saved_meanwhile_is_a_conflict_and_stays() {
    for replacement in [text("version = 1 # mine\n"), Replacement::Delete] {
        let home = tempfile::tempdir().unwrap();
        let store = HooksStore::new(home.path());
        let path = store.user.clone();
        fs::write(&path, "# old\n").unwrap();
        let saved_to = path.clone();
        crate::config_writer::meanwhile::before_next(move || {
            fs::write(saved_to, "# theirs\n").unwrap();
        });

        assert_eq!(
            edit(&store, &store.user(), replacement).await,
            Err(ErrorCode::ConfigConflict)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "# theirs\n");
    }
}

// Covers: the user's hooks file may be a link, as into a dotfiles folder, and
// stays one until it is deleted, also when it leads nowhere, but a project's
// file is never written through one.
// Owner: hooks files.
#[cfg(unix)]
#[tokio::test]
async fn only_the_users_hooks_are_written_through_a_link() {
    let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = HooksStore::new(home.path());
    let kept = home.path().join("kept.toml");
    fs::write(&kept, "# old\n").unwrap();
    std::os::unix::fs::symlink(&kept, &store.user).unwrap();
    let mine = || text("version = 1 # mine\n");

    assert_eq!(edit(&store, &store.user(), mine()).await, Ok(()));
    assert!(store.user.is_symlink());
    assert_eq!(fs::read_to_string(&kept).unwrap(), "version = 1 # mine\n");

    let path = crate::hooks::project_hooks_path(project.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&kept, &path).unwrap();
    let target = HooksTarget::Project {
        root: project.path().to_owned(),
        path,
    };
    let theirs = text("version = 1 # project\n");
    assert_eq!(
        edit(&store, &target, theirs).await,
        Err(ErrorCode::InvalidParams)
    );
    assert_eq!(fs::read_to_string(&kept).unwrap(), "version = 1 # mine\n");

    fs::remove_file(&kept).unwrap();
    assert_eq!(
        edit(&store, &store.user(), Replacement::Delete).await,
        Ok(())
    );
    assert!(!store.user.is_symlink());
}
