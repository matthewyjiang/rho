use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;

#[cfg(unix)]
/// Which file a path names: equal identities are the same file, unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    device: u64,
    inode: u64,
    size: u64,
    modified_secs: i64,
    modified_nanos: i64,
}

#[cfg(unix)]
impl FileIdentity {
    pub fn of(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.size(),
            modified_secs: metadata.mtime(),
            modified_nanos: metadata.mtime_nsec(),
        }
    }
}

#[cfg(windows)]
/// Which file a path names: equal identities are the same file, unchanged.
/// An installer replaces a running binary by renaming it away and writing a
/// new file. Its write time tells it apart: NTFS name tunneling gives a file
/// that takes a name within seconds of the old one leaving it the old one's
/// creation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    created: u64,
    modified: u64,
    size: u64,
}

#[cfg(windows)]
impl FileIdentity {
    pub fn of(metadata: &fs::Metadata) -> Self {
        Self {
            created: metadata.creation_time(),
            modified: metadata.last_write_time(),
            size: metadata.file_size(),
        }
    }
}
