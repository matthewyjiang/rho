//! Each append owns a fresh file. The extension supplies neither a filename
//! nor a handle it can reuse to change an earlier record.
use std::{fs::File, io::Write, path::Path};

use anyhow::{ensure, Context};
use uuid::Uuid;

pub(super) fn append(root: &Path, directory: &str, text: &str) -> anyhow::Result<()> {
    ensure!(root.is_absolute(), "expected an absolute log root");
    validate_directory(directory)?;
    let name = format!("rho-{}.jsonl", Uuid::new_v4());
    let mut file = create(root, directory, &name).context("could not create extension log")?;
    file.write_all(text.as_bytes())
        .context("could not write extension log")
}

pub(super) fn validate_directory(directory: &str) -> anyhow::Result<()> {
    for name in directory.split('/') {
        crate::session::uploads::validate_component(name).context("invalid log directory")?;
    }
    Ok(())
}

fn create(root: &Path, directory: &str, name: &str) -> anyhow::Result<File> {
    #[cfg(target_os = "linux")]
    match create_beneath(root, directory, name) {
        // Pre-5.6 kernels use the same handle-relative walk as macOS.
        Err(error)
            if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOSYS) => {}
        result => return result,
    }
    create_relative(root, directory, name)
}

#[cfg(target_os = "linux")]
fn create_beneath(root: &Path, directory: &str, name: &str) -> anyhow::Result<File> {
    use rustix::fd::OwnedFd;
    use rustix::fs::{mkdirat, open, openat2, Mode, OFlags, ResolveFlags};
    use rustix::io::Errno;
    use std::ffi::OsStr;
    use std::path::Component;

    let dir = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::PATH;
    let descend = |parent: &OwnedFd, child: &OsStr, resolve| {
        let lookup = || openat2(parent, child, dir, Mode::empty(), resolve);
        match lookup() {
            Err(Errno::NOENT) => {
                match mkdirat(parent, child, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error),
                }
                lookup()
            }
            result => result,
        }
    };
    let mut base = open("/", dir, Mode::empty())?;
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS;
    for part in root.components().skip(1) {
        let Component::Normal(child) = part else {
            anyhow::bail!("expected a resolved log root");
        };
        base = descend(&base, child, resolve)?;
    }
    let resolve = resolve | ResolveFlags::NO_XDEV;
    // Resolve the entire extension path in the create syscall, even after
    // making missing directories: a renamed parent can't redirect the log.
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::APPEND | OFlags::CLOEXEC;
    let path = Path::new(directory).join(name);
    let create = || openat2(&base, &path, flags, Mode::RUSR | Mode::WUSR, resolve);
    let file = match create() {
        Err(Errno::NOENT) => {
            let mut parent = base.try_clone()?;
            for child in directory.split('/') {
                parent = descend(&parent, child.as_ref(), resolve)?;
            }
            create()?
        }
        result => result?,
    };
    Ok(file.into())
}

fn create_relative(root: &Path, directory: &str, name: &str) -> anyhow::Result<File> {
    use crate::session::uploads::Dir;
    use std::io::ErrorKind;

    // Dir::home walks without following links (including NT reparse points).
    // Existing project directories need not have private upload permissions.
    let mut existing = root;
    let mut dir = loop {
        match Dir::home(existing) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                existing = existing.parent().context("missing log root")?;
            }
            result => break result?,
        }
    };
    let missing = root.strip_prefix(existing)?.iter();
    for child in missing.chain(directory.split('/').map(std::ffi::OsStr::new)) {
        let child = child.to_str().context("invalid log directory")?;
        dir = match dir.create(child) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => dir.home_child(child)?,
            result => result?,
        };
    }
    Ok(dir.file(name)?)
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod tests;
