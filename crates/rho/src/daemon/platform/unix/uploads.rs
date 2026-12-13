//! All mutations are relative to a pinned directory, including cleanup.
use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawFd, FromRawFd, IntoRawFd},
    },
    path::{Component, Path},
};

pub(crate) struct Dir(File);

fn component(name: &OsStr) -> io::Result<CString> {
    if name.is_empty() || name == "." || name == ".." || name.as_bytes().contains(&b'/') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(CString::new(name.as_bytes())?)
}

fn checked(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn private(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

impl Dir {
    pub(crate) fn home(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() || path.parent().is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut dir = Self(File::open("/")?);
        for part in path.components().skip(1) {
            let Component::Normal(name) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            dir = Self(dir.at(&component(name)?, libc::O_DIRECTORY)?);
        }
        Ok(dir)
    }

    fn at(&self, name: &CStr, flags: libc::c_int) -> io::Result<File> {
        // SAFETY: live directory, terminated name, mode supplied for O_CREAT.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        checked(fd)?;
        // SAFETY: openat returned a fresh descriptor, transferred once.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(crate) fn open(&self, name: &str) -> io::Result<Self> {
        let dir = self.at(&component(name.as_ref())?, libc::O_DIRECTORY)?;
        private(&dir)?;
        Ok(Self(dir))
    }

    pub(crate) fn create(&self, name: &str) -> io::Result<Self> {
        let child = component(name.as_ref())?;
        // SAFETY: live directory and terminated child name.
        checked(unsafe { libc::mkdirat(self.0.as_raw_fd(), child.as_ptr(), 0o700) })?;
        self.open(name)
    }

    pub(crate) fn file(&self, name: &str) -> io::Result<File> {
        self.at(
            &component(name.as_ref())?,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )
    }

    pub(crate) fn file_size(&self, name: &str) -> io::Result<u64> {
        let file = self.at(&component(name.as_ref())?, libc::O_NONBLOCK)?;
        private(&file)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o111 != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(meta.len())
    }

    pub(crate) fn publish(&self, from: &str, to: &str) -> io::Result<()> {
        let fd = self.0.as_raw_fd();
        let from = component(from.as_ref())?;
        let to = component(to.as_ref())?;
        // SAFETY: both names are terminated and relative to the live directory.
        #[cfg(target_os = "linux")]
        return checked(unsafe {
            libc::renameat2(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE)
        });
        #[cfg(target_os = "macos")]
        return checked(unsafe {
            libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL)
        });
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn unlink(&self, name: &str) -> io::Result<()> {
        self.remove(name, 0)
    }

    pub(crate) fn rmdir(&self, name: &str) -> io::Result<()> {
        self.remove(name, libc::AT_REMOVEDIR)
    }

    fn remove(&self, name: &str, flags: libc::c_int) -> io::Result<()> {
        let child = component(name.as_ref())?;
        // SAFETY: live directory and terminated child name.
        checked(unsafe { libc::unlinkat(self.0.as_raw_fd(), child.as_ptr(), flags) })
    }

    pub(crate) fn names(&self) -> io::Result<Vec<String>> {
        let file = self.at(c".", libc::O_DIRECTORY)?;
        // SAFETY: the new descriptor has its own directory offset. fdopendir
        // takes ownership on success only.
        let stream = unsafe { libc::fdopendir(file.as_raw_fd()) };
        if stream.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _ = file.into_raw_fd();
        let mut names = Vec::new();
        // SAFETY: exclusive live stream, each name copied before the next
        // call, closed once below. A null entry with errno set is not EOF.
        unsafe {
            let result = loop {
                #[cfg(target_os = "linux")]
                let errno = libc::__errno_location();
                #[cfg(target_os = "macos")]
                let errno = libc::__error();
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                {
                    *errno = 0;
                }
                let entry = libc::readdir(stream);
                if entry.is_null() {
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    if *errno != 0 {
                        break Err(io::Error::last_os_error());
                    }
                    break Ok(names);
                }
                match CStr::from_ptr((*entry).d_name.as_ptr()).to_str() {
                    Ok("." | "..") => (),
                    Ok(name) => names.push(name.to_owned()),
                    Err(_) => break Err(io::ErrorKind::InvalidData.into()),
                }
            };
            libc::closedir(stream);
            result
        }
    }
}
