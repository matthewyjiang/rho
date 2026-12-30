use std::{io, ptr};

use rho_local_ipc::CurrentUser;
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_SUCCESS},
    Security::{
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        EqualSid, GetAce, GetSecurityDescriptorControl, ACCESS_ALLOWED_ACE, ACE_HEADER,
        DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SE_DACL_PROTECTED,
    },
    Storage::FileSystem::FILE_ALL_ACCESS,
};

/// Require precisely our protected full-control grant, not just a matching owner.
pub(super) fn verify_upload(file: &std::fs::File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle as _;

    let user = CurrentUser::query()?;
    let mut owner = ptr::null_mut();
    let mut acl = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: file stays open and all requested outputs have writable storage.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let mut control = 0;
    let mut revision = 0;
    let mut ace = ptr::null_mut();
    // SAFETY: Windows returns a validated descriptor. Owner, ACL and its ACE
    // borrow that allocation until LocalFree. Check the ACE type before using
    // the ACCESS_ALLOWED_ACE layout (SidStart begins a variable-length SID).
    let private = unsafe {
        const ACCESS_ALLOWED_ACE_TYPE: u8 = 0; // winnt.h
        let valid = !owner.is_null()
            && EqualSid(owner, user.sid()) != 0
            && GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0
            && control & SE_DACL_PROTECTED != 0
            && !acl.is_null()
            && (*acl).AceCount == 1
            && GetAce(acl, 0, &mut ace) != 0
            && (*ace.cast::<ACE_HEADER>()).AceType == ACCESS_ALLOWED_ACE_TYPE
            && (*ace.cast::<ACE_HEADER>()).AceFlags == 0;
        let grant = ace.cast::<ACCESS_ALLOWED_ACE>();
        let private = valid
            && (*grant).Mask == FILE_ALL_ACCESS
            && EqualSid(ptr::addr_of_mut!((*grant).SidStart).cast(), user.sid()) != 0;
        LocalFree(descriptor);
        private
    };
    if !private {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
