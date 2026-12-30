use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrivateDirError {
    #[error("rho daemon directory {path} is not a directory; remove it and retry")]
    NotADirectory { path: PathBuf },
    #[cfg(unix)]
    #[error(
        "rho daemon directory {path} is owned by uid {owner}, not uid {uid}; remove it and retry"
    )]
    WrongOwner { path: PathBuf, owner: u32, uid: u32 },
    #[cfg(unix)]
    #[error(
        "rho daemon directory {path} has mode {mode:04o} but must not be accessible to group or others; run `chmod 700 {path}`"
    )]
    InsecureMode { path: PathBuf, mode: u32 },
    #[error("could not prepare rho daemon directory {path}: {message}")]
    Io { path: PathBuf, message: String },
}

/// Creates or verifies a real directory. Unix also requires ownership by
/// the effective user and no group or other access.
pub fn prepare_private_dir(path: &Path) -> Result<(), PrivateDirError> {
    let io_error = |error: io::Error| PrivateDirError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    };
    match crate::create_private_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(io_error(error)),
    }
    // Not following symlinks: a link could point anywhere.
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    verify_private_dir(path, &metadata)
}

/// Verifies that `metadata`, read from `path` without following symlinks, is
/// of a real directory, with ownership and mode checked on Unix.
pub fn verify_private_dir(path: &Path, metadata: &fs::Metadata) -> Result<(), PrivateDirError> {
    if !metadata.is_dir() || metadata.is_symlink() {
        return Err(PrivateDirError::NotADirectory {
            path: path.to_path_buf(),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        // SAFETY: geteuid takes no pointers and cannot fail.
        let uid = unsafe { libc::geteuid() };
        if metadata.uid() != uid {
            return Err(PrivateDirError::WrongOwner {
                path: path.to_path_buf(),
                owner: metadata.uid(),
                uid,
            });
        }
        let mode = metadata.mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(PrivateDirError::InsecureMode {
                path: path.to_path_buf(),
                mode,
            });
        }
    }
    Ok(())
}
