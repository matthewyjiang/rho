use super::*;
use pretty_assertions::assert_eq;
use std::{fs, io::Write};

// Covers: startup removes only staging; an existing receipt is never replaced,
// even by a verified batch. Deletion is scoped to the resolved workspace and id.
// Owner: session upload storage.
#[test]
fn collision_and_startup_never_erase_a_published_directory() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path();
    #[cfg(unix)]
    let home = &home.canonicalize()?;
    let owner = Owner::new(Path::new("first"), "../not-a-component");
    let other = Owner::new(Path::new("second"), "../not-a-component");
    let id = Uuid::new_v4().to_string();
    let target = owner.path(home).join(&id);
    let part = format!("{PART}{id}");
    let first = Staging::create(owner.directory(home)?, &id)?;
    first.files().file("first")?.write_all(b"only")?;
    first.publish()?;
    let second = Staging::create(owner.directory(home)?, &id)?;
    second.files().file("second")?.write_all(b"new")?;
    assert!(second.publish().is_err());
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
