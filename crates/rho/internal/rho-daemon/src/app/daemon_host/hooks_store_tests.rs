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
        .edit(target, &read, SavedPart::Whole, |_| Ok(replacement))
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
        rho_atomic_file::meanwhile::before_next(move || {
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

    let path = rho_sessions::hooks::project_hooks_path(project.path());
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

// Covers: a session that starts while the hooks file is saved finds no hooks,
// and so runs without the one that blocks a tool.
// Owner: hooks store on Windows
#[cfg(windows)]
#[test]
fn hooks_are_there_while_their_file_is_saved() {
    use rho_atomic_file::{replace_if_unchanged, ReplacedAccess, Replacement};
    use rho_sessions::{hooks::HookCatalog, workspace::ProjectTrust};
    use std::process::Command;

    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("hooks.toml");
    let texts = ["1s", "10s"].map(|timeout| {
        format!(
            "version = 1\n[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\ntools = [\"bash\"]\ncommand = [\"git\"]\ntimeout = \"{timeout}\"\n"
        )
    });
    fs::write(&path, &texts[0]).unwrap();
    // A new file has neither attribute.
    let marked = Command::new("attrib")
        .args(["+h", "+i"])
        .arg(&path)
        .status();
    assert!(marked.unwrap().success());

    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for save in 0..200 {
                let (old, new) = (&texts[save % 2], &texts[(save + 1) % 2]);
                let replaced = replace_if_unchanged(
                    &path,
                    Some(old.as_bytes()),
                    new.as_bytes(),
                    ReplacedAccess::KeptOrPrivate,
                );
                assert_eq!(replaced.unwrap(), Replacement::Done);
            }
        });
        while !writer.is_finished() {
            let hooks = HookCatalog::discover(Some(home.path()), None, ProjectTrust::Trusted);
            assert_eq!(
                (hooks.has_blocking_hooks(), hooks.problems()),
                (true, &[][..])
            );
        }
    });
}
