//! Letting the same people use a file that replaces another.

use std::{
    fs::{File, Metadata},
    io,
};

/// Gives `file` the owner, group and permissions of `original`, and on
/// Linux its access control list. Fails when they cannot be kept.
#[cfg(unix)]
pub(super) fn copy(original: &File, file: &File) -> io::Result<()> {
    let metadata = original.metadata()?;
    keep_owner(file, &metadata)?;
    #[cfg(target_os = "linux")]
    copy_list(original, file)?;
    file.set_permissions(metadata.permissions())
}

/// [`copy`], but the file stays with this user, or in their group, where the
/// original's owner or group may not be given to it.
#[cfg(unix)]
pub(super) fn copy_where_possible(original: &File, file: &File) -> io::Result<()> {
    use std::{
        fs::Permissions,
        os::unix::fs::{fchown, MetadataExt, PermissionsExt},
    };
    let (metadata, now) = (original.metadata()?, file.metadata()?);
    let (uid, gid) = (metadata.uid(), metadata.gid());
    let group_kept = now.gid() == gid || fchown(file, /*uid*/ None, Some(gid)).is_ok();
    let owner_kept = now.uid() == uid || fchown(file, Some(uid), /*gid*/ None).is_ok();
    #[cfg(target_os = "linux")]
    if group_kept {
        copy_list(original, file)?;
    } else if acl::get(original)?.is_some() {
        // The list says what the owning group may do, so it is not for
        // another, and without it those it lets in would be locked out.
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "could not keep the file's access control list, since its group cannot be kept",
        ));
    } else {
        acl::remove(file)?;
    }
    // Last: a change of owner clears the set-user-ID bit.
    let mode = mode_for(metadata.mode(), owner_kept, group_kept);
    file.set_permissions(Permissions::from_mode(mode))
}

/// The permissions of a file that takes the place of one with `mode`. When its
/// group changes, that group and everyone may do only what both could, since
/// who was in the old one now counts as anyone. Nobody runs a file as an owner
/// or group it was not made for.
#[cfg(unix)]
fn mode_for(mode: u32, owner_kept: bool, group_kept: bool) -> u32 {
    let mode = if owner_kept && group_kept {
        mode
    } else {
        mode & 0o777
    };
    if group_kept {
        mode
    } else {
        let both = (mode >> 3) & mode & 0o007;
        (mode & 0o700) | (both << 3) | both
    }
}

/// Before the permissions: with a list, their group bits are its mask, so
/// without it they would let the whole group do what one entry may.
#[cfg(target_os = "linux")]
fn copy_list(original: &File, file: &File) -> io::Result<()> {
    acl::copy(original, file).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not keep the file's access control list: {error}"),
        )
    })
}

/// `ReplaceFileW` keeps the replaced file's access control list. The owner is
/// then the daemon's user.
#[cfg(not(unix))]
pub(super) fn copy(original: &File, file: &File) -> io::Result<()> {
    let metadata: Metadata = original.metadata()?;
    file.set_permissions(metadata.permissions())
}

#[cfg(not(unix))]
pub(super) use copy as copy_where_possible;

/// Who may use a file on Windows: the entries of its access control list,
/// which of them came from its folder, and whether it takes its folder's.
#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub struct AccessList(
    /// A security descriptor with nothing but the list, aligned as one.
    Vec<usize>,
);

#[cfg(windows)]
impl AccessList {
    /// The list of `file`, which is open to read it (`READ_CONTROL`).
    pub(super) fn of(file: &File) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Win32::Security::{
            GetKernelObjectSecurity, GetSecurityDescriptorControl, SetSecurityDescriptorControl,
            DACL_SECURITY_INFORMATION, SE_DACL_AUTO_INHERITED, SE_DACL_AUTO_INHERIT_REQ,
        };

        let mut length = 0;
        // SAFETY: a size of 0 asks for the length and writes nothing else.
        unsafe {
            GetKernelObjectSecurity(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                0,
                &mut length,
            )
        };
        let mut descriptor = vec![0_usize; (length as usize).div_ceil(size_of::<usize>())];
        // SAFETY: `descriptor` has room for the `length` bytes the call may
        // write.
        done(unsafe {
            GetKernelObjectSecurity(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                descriptor.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        })?;
        let (mut control, mut revision) = (0, 0);
        // SAFETY: the call above filled `descriptor`.
        done(unsafe {
            GetSecurityDescriptorControl(
                descriptor.as_mut_ptr().cast(),
                &mut control,
                &mut revision,
            )
        })?;
        if control & SE_DACL_AUTO_INHERITED != 0 {
            // Without the request, the file given the list forgets that
            // entries came from its folder.
            // SAFETY: as above.
            done(unsafe {
                SetSecurityDescriptorControl(
                    descriptor.as_mut_ptr().cast(),
                    SE_DACL_AUTO_INHERIT_REQ,
                    SE_DACL_AUTO_INHERIT_REQ,
                )
            })?;
        }
        Ok(Self(descriptor))
    }

    /// Compare DACL policy, not descriptor offsets, unused ACL space or padding.
    /// Keep each complete entry (type, flags, rights, identity and any conditions)
    /// in order. Never format these values in test failures.
    #[cfg(test)]
    fn policy(&self) -> (u16, Vec<&[u8]>) {
        use windows_sys::Win32::Security::{
            GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, ACE_HEADER,
        };

        let descriptor = self.0.as_ptr().cast_mut().cast();
        let (mut control, mut revision) = (0, 0);
        let (mut present, mut defaulted) = (0, 0);
        let mut acl = std::ptr::null_mut();
        // SAFETY: `of` obtained this complete descriptor from Windows. The
        // ACL and its entries borrow it and no pointer outlives `self`.
        unsafe {
            done(GetSecurityDescriptorControl(
                descriptor,
                &mut control,
                &mut revision,
            ))
            .unwrap();
            done(GetSecurityDescriptorDacl(
                descriptor,
                &mut present,
                &mut acl,
                &mut defaulted,
            ))
            .unwrap();
            assert!(present != 0 && !acl.is_null());
            let mut entries = Vec::new();
            for index in 0..(*acl).AceCount {
                let mut ace = std::ptr::null_mut();
                done(GetAce(acl, index.into(), &mut ace)).unwrap();
                let size = (*ace.cast::<ACE_HEADER>()).AceSize;
                entries.push(std::slice::from_raw_parts(ace.cast(), size.into()));
            }
            (control, entries)
        }
    }

    #[cfg(test)]
    pub(super) fn same_access(&self, other: &Self) -> bool {
        self.policy() == other.policy()
    }

    /// ReplaceFileW can append the folder's grants on an unprotected file.
    /// Only accept an exact second copy of plain allows, now marked inherited.
    #[cfg(test)]
    pub(super) fn only_inherits_duplicates(&self, other: &Self) -> bool {
        use windows_sys::Win32::Security::{
            INHERITED_ACE, SE_DACL_AUTO_INHERITED, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_PRESENT,
            SE_SELF_RELATIVE,
        };
        let (before, original) = self.policy();
        let (after, current) = other.policy();
        before == SE_SELF_RELATIVE | SE_DACL_PRESENT
            && after == before | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ
            && current.len() == 2 * original.len()
            && !original.is_empty()
            && current.starts_with(&original)
            && original
                .iter()
                .zip(&current[original.len()..])
                .all(|(a, b)| {
                    a.starts_with(&[0, 0])
                        && b.starts_with(&[0, INHERITED_ACE as u8])
                        && a[2..] == b[2..]
                })
    }

    /// Makes it the list of `file`, which is open to change it
    /// (`WRITE_DAC`), exactly: nothing is taken anew from the folder.
    pub(super) fn give_to(&self, file: &File) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Win32::Security::{SetKernelObjectSecurity, DACL_SECURITY_INFORMATION};

        // SAFETY: the descriptor is a whole one, which the call only reads.
        done(unsafe {
            SetKernelObjectSecurity(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                self.0.as_ptr().cast_mut().cast(),
            )
        })
    }
}

#[cfg(windows)]
fn done(result: windows_sys::core::BOOL) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn keep_owner(file: &File, metadata: &Metadata) -> io::Result<()> {
    use std::os::unix::fs::{fchown, MetadataExt};
    let now = file.metadata()?;
    if (now.uid(), now.gid()) == (metadata.uid(), metadata.gid()) {
        return Ok(());
    }
    fchown(file, Some(metadata.uid()), Some(metadata.gid())).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not keep the file's owner and group: {error}"),
        )
    })
}

/// A file's POSIX access control list, as the extended attribute Linux
/// keeps it in.
#[cfg(target_os = "linux")]
pub(super) mod acl {
    use std::{ffi::CStr, fs::File, io, os::fd::AsRawFd as _, ptr};

    const NAME: &CStr = c"system.posix_acl_access";

    /// Gives `file` the list of `original`, or none when that has none,
    /// also where `file` got one from its folder.
    pub(super) fn copy(original: &File, file: &File) -> io::Result<()> {
        match get(original)? {
            Some(list) => set(file, &list),
            None => remove(file),
        }
    }

    /// The list of `file`; `None` when it has none or its filesystem keeps
    /// none.
    pub(crate) fn get(file: &File) -> io::Result<Option<Vec<u8>>> {
        // SAFETY: a size of 0 asks for the length and writes nothing.
        let length =
            unsafe { libc::fgetxattr(file.as_raw_fd(), NAME.as_ptr(), ptr::null_mut(), 0) };
        let Ok(length) = usize::try_from(length) else {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::ENODATA | libc::EOPNOTSUPP) => Ok(None),
                _ => Err(error),
            };
        };
        let mut list = vec![0; length];
        // SAFETY: `list` has room for the `length` bytes the call may write.
        let read = unsafe {
            libc::fgetxattr(
                file.as_raw_fd(),
                NAME.as_ptr(),
                list.as_mut_ptr().cast(),
                length,
            )
        };
        let read = usize::try_from(read).map_err(|_| io::Error::last_os_error())?;
        list.truncate(read);
        Ok(Some(list))
    }

    pub(crate) fn set(file: &File, list: &[u8]) -> io::Result<()> {
        // SAFETY: `list` is readable for its length.
        let set = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                NAME.as_ptr(),
                list.as_ptr().cast(),
                list.len(),
                0,
            )
        };
        done(set)
    }

    /// Takes the list of `file` away, if it has one.
    pub(super) fn remove(file: &File) -> io::Result<()> {
        if get(file)?.is_none() {
            return Ok(());
        }
        // SAFETY: the call takes only the open file and a C string.
        done(unsafe { libc::fremovexattr(file.as_raw_fd(), NAME.as_ptr()) })
    }

    fn done(result: libc::c_int) -> io::Result<()> {
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(all(test, unix))]
#[path = "access_tests.rs"]
mod tests;
