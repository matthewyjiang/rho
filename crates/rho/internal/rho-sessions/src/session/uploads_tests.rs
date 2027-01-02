use super::*;
use pretty_assertions::assert_eq;
use std::{fs, io::Write};

// Covers: startup removes only staging; an existing receipt is never replaced,
// even by a verified batch. Deletion is scoped to the resolved workspace and id.
// Owner: session upload storage.
#[test]
fn collision_and_startup_never_erase_a_published_directory() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = &rho_other_agents::paths::canonicalize(temp.path())?;
    let owner = Owner::new(Path::new("first"), "../not-a-component");
    let other = Owner::new(Path::new("second"), "../not-a-component");
    let id = Uuid::new_v4().to_string();
    let target = owner.path(home).join(&id);
    let part = format!("{PART}{id}");
    let mut first = Staging::create(owner.directory(home)?, &id)?;
    first.files().file("first")?.write_all(b"only")?;
    first.publish()?;
    drop(first);
    let mut second = Staging::create(owner.directory(home)?, &id)?;
    second.files().file("second")?.write_all(b"new")?;
    assert!(second.publish().is_err());
    drop(second);
    assert!(!owner.path(home).join(&part).exists());
    owner.directory(home)?.create(&part)?.file("unfinished")?;
    other.directory(home)?.create(&id)?;
    reconcile(home)?;
    assert_eq!(fs::read(target.join("first"))?, b"only");
    assert!(!owner.path(home).join(part).exists());
    owner.discard(home)?;
    assert!(!target.exists());
    assert!(other.path(home).join(id).is_dir());
    Ok(())
}

// Covers: a redirected home or owner directory cannot turn cleanup into
// deletion elsewhere, and a readable-by-others store cannot be reused.
// Owner: Unix private filesystem boundary.
#[cfg(unix)]
#[test]
fn owner_checks_refuse_links_and_shared_directories() -> io::Result<()> {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = tempfile::tempdir()?;
    let home = root.path().canonicalize()?;
    let owner = Owner::new(&home, "session");
    symlink(&home, home.join("redirect"))?;
    assert!(owner.directory(&home.join("redirect")).is_err());
    let outside = home.join("elsewhere");
    fs::create_dir(&outside)?;
    fs::create_dir(home.join(ROOT))?;
    fs::set_permissions(home.join(ROOT), fs::Permissions::from_mode(0o755))?;
    assert!(owner.directory(&home).is_err());
    fs::set_permissions(home.join(ROOT), fs::Permissions::from_mode(0o700))?;
    symlink(&outside, owner.path(&home))?;
    assert!(owner.directory(&home).is_err());
    assert!(owner.discard(&home).is_err());
    assert!(outside.is_dir());
    Ok(())
}

// Covers: only an explicit retirement authorizes retry after failed cleanup.
// Owner: session attachment recovery.
#[test]
fn locked_retirement_is_recoverable_at_startup() -> io::Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().canonicalize()?;
    let owner = Owner::new(Path::new("workspace"), "gone");
    let key = Uuid::new_v4().to_string();
    let files = owner.directory(&root)?.create(&key)?;
    files.file("payload")?;
    let obstacle = files.create("unexpected")?;
    assert!(owner.discard(&root).is_err());
    assert!(owner.directory(&root).is_err());
    drop(obstacle);
    files.rmdir("unexpected")?;
    drop(files);
    reconcile(&root)?;
    assert!(!owner.path(&root).exists());
    Ok(())
}

// Covers: an uncommitted deletion authorizes startup to destroy files, or a
// deleted session's files stay where Rho 4.0 moved them.
// Owner: durable retirement evidence.
#[test]
fn pending_intent_is_not_a_deletion() -> io::Result<()> {
    let [temp, moved] = [tempfile::tempdir()?, tempfile::tempdir()?];
    let state = moved.path().canonicalize()?.join("state");
    rho_atomic_file::create_private_dir(&state.join("sessions"))?;
    drop(ensure(&Dir::home(&state)?, ROOT)?);
    fs::write(state.join("home.lock"), "")?;
    for home in [&temp, &moved] {
        deletes_only_with_evidence(&home.path().canonicalize()?)?;
    }
    assert!(!moved.path().join(ROOT).exists());
    Ok(())
}

fn deletes_only_with_evidence(home: &Path) -> io::Result<()> {
    let cwd = home.join("work");
    let store = super::super::session_root_in(home);
    let session =
        super::super::Session::create_with_id_in_root_for_test(&store, &cwd, "retained").unwrap();
    let resolved = super::super::persistence::ResolvedSession {
        cwd: cwd.clone(),
        id: "retained".to_owned(),
        path: session.path().to_owned(),
    };
    drop(session);
    let owner = Owner::new(&cwd, "retained");
    let batch = Uuid::new_v4().to_string();
    owner.directory(home)?.create(&batch)?.file("slot")?;
    drop(prepare_delete(&store, &resolved).unwrap().unwrap());
    // Take only this workspace offline. The store root also contains the
    // shared index, which Windows cannot rename while its database is open.
    let workspace = super::super::layout::session_dir_in_root(&store, &cwd);
    let offline = home.join("offline");
    fs::rename(&workspace, &offline).expect("move the transcript workspace offline");
    assert!(reconcile(home).is_err());
    assert!(!workspace.exists());
    assert!(owner.path(home).join(&batch).join("slot").is_file());
    fs::rename(&offline, &workspace).expect("restore the transcript workspace");
    reconcile(home)?;
    assert!(owner.path(home).join(&batch).join("slot").is_file());
    drop(prepare_delete(&store, &resolved).unwrap().unwrap());
    fs::remove_file(resolved.path)?;
    reconcile(home)?;
    assert!(!owner.path(home).exists());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn inherited_allow_entry_is_refused_before_creation() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let status = std::process::Command::new("/bin/chmod")
        .args(["+a", "everyone allow read,file_inherit,directory_inherit"])
        .arg(&home)
        .status()?;
    assert!(status.success());
    assert!(Owner::new(Path::new("work"), "private")
        .directory(&home)
        .is_err());
    assert!(!home.join(ROOT).exists());
    Ok(())
}

// Covers: an interrupted daemon discard leaves only a temporary file, not
// permission to retire the owner or disturb a live standalone delete.
// Owner: exclusive startup reconciliation.
#[test]
fn startup_cleans_only_abandoned_discard_staging() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    let cwd = home.join("work");
    let owner = Owner::new(&cwd, "unsaved");
    let id = Uuid::new_v4().to_string();
    let mut batch = Staging::create(owner.directory(&home)?, &id)?;
    batch.files().file("slot")?.write_all(&[42])?;
    batch.publish()?;
    drop(batch);
    let mut staged = owner.stage_discard(&home)?.unwrap();
    // Simulate exit without rollback, releasing the pinned directory too.
    let abandoned = home.join(ROOT).join(staged.temp.take().unwrap());
    drop(staged);
    assert!(abandoned.is_file());

    let unrelated = format!("{DISCARD_STAGE}{id}.backup");
    Dir::home(&home)?.open(ROOT)?.file(&unrelated)?;
    let saved = Owner::new(&cwd, "saved");
    saved.directory(&home)?;
    let mut standalone = saved
        .stage(
            &home,
            &Evidence::Deleting {
                cwd,
                id: "saved".into(),
                transcript: "saved.jsonl".into(),
            },
        )?
        .unwrap();
    reconcile(&home)?;
    standalone.publish()?;
    standalone.cancel()?;
    assert_eq!(fs::read(owner.path(&home).join(id).join("slot"))?, [42]);
    assert!(!abandoned.exists());
    assert!(home.join(ROOT).join(unrelated).is_file());
    Ok(())
}
