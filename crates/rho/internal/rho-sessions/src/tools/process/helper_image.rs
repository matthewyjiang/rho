//! Pin the executable before checking it. An installer can replace the
//! installed name between any check and exec.

use std::{io, path::PathBuf};

pub(crate) struct Image {
    #[cfg(not(target_os = "linux"))]
    dir: tempfile::TempDir,
}

impl Image {
    pub(super) fn path(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        return PathBuf::from("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        self.dir.path().join("rho")
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn pin() -> io::Result<Image> {
    Ok(Image {})
}

#[cfg(not(target_os = "linux"))]
use rho_atomic_file::FileIdentity;

#[cfg(not(target_os = "linux"))]
static IMAGE: std::sync::OnceLock<(PathBuf, FileIdentity)> = std::sync::OnceLock::new();

#[cfg(not(target_os = "linux"))]
pub(crate) fn remember() {
    let Ok(path) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return;
    };
    if let Ok(metadata) = path.metadata() {
        let _ = IMAGE.set((path, FileIdentity::of(&metadata)));
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn pin() -> io::Result<Image> {
    let (path, expected) = IMAGE
        .get()
        .ok_or_else(|| io::Error::other("no executable path"))?;
    use std::os::unix::fs::PermissionsExt;
    let image = Image {
        dir: tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?,
    };
    let link = image.path();
    std::fs::hard_link(path, &link)?;
    if FileIdentity::of(&link.symlink_metadata()?) != *expected {
        return Err(io::Error::other("executable replaced"));
    }
    Ok(image)
}
