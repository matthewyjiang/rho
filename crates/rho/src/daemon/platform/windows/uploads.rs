//! Private uploads on local NTFS. Walk one component per NT open and never
//! reconstruct a path for enumeration, publication or removal.

use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle as _},
    path::Path,
    ptr,
    sync::{Arc, Mutex},
};

use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FileNamesInformation, FileRenameInformation, NtCreateFile, NtQueryDirectoryFile,
            NtSetInformationFile, FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE,
            FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION,
            FILE_SYNCHRONOUS_IO_NONALERT,
        },
    },
    Win32::{
        Foundation::{
            RtlNtStatusToDosError, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_NO_MORE_FILES,
            UNICODE_STRING,
        },
        Storage::FileSystem::{
            FileDispositionInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW,
            GetVolumeInformationByHandleW, QueryDosDeviceW, SetFileInformationByHandle,
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_GENERIC_READ,
            FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, SYNCHRONIZE, VOLUME_NAME_NT,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

use super::security::{verify_upload, OwnerOnly};

/// Keep ancestors open without delete sharing for as long as a descendant
/// directory is in use. A directory's enumeration cursor belongs to its handle.
pub(crate) struct Dir {
    file: Arc<File>,
    ancestors: Vec<Arc<File>>,
    scan: Mutex<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Home,
    Directory,
    File,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Open,
    Create,
    MoveOrRemove,
    ReadTranscript,
}

impl Dir {
    pub(crate) fn home(path: &Path) -> io::Result<Self> {
        // Path::components would silently normalize embedded dots and separators.
        let path = crate::paths::without_verbatim_prefix(path.to_owned());
        let path = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let [drive, b':', b'\\', ..] = path.as_bytes() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if !drive.is_ascii_alphabetic() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let root = local_root(*drive)?;
        let (file, _) = acquire(None, &root, Kind::Home, Action::Open)?;
        require_ntfs(&file)?;
        let mut dir = Self {
            file: Arc::new(file),
            ancestors: Vec::new(),
            scan: Mutex::new(()),
        };
        for name in path[3..].split('\\') {
            dir = dir.home_child(name)?;
        }
        Ok(dir)
    }

    pub(crate) fn home_child(mut self, name: &str) -> io::Result<Self> {
        let (file, _) = self.child(name, Kind::Home, Action::Open)?;
        self.ancestors.push(self.file);
        self.file = Arc::new(file);
        Ok(self)
    }

    pub(crate) fn open(&self, name: &str) -> io::Result<Self> {
        self.directory(name, Action::Open)
    }

    pub(crate) fn create(&self, name: &str) -> io::Result<Self> {
        self.directory(name, Action::Create)
    }

    fn directory(&self, name: &str, action: Action) -> io::Result<Self> {
        let (file, _) = self.child(name, Kind::Directory, action)?;
        let mut ancestors = self.ancestors.clone();
        ancestors.push(Arc::clone(&self.file));
        Ok(Self {
            file: Arc::new(file),
            ancestors,
            scan: Mutex::new(()),
        })
    }

    fn child(&self, name: &str, kind: Kind, action: Action) -> io::Result<(File, u64)> {
        component(name)?;
        acquire(Some(&self.file), name, kind, action)
    }

    pub(crate) fn file(&self, name: &str) -> io::Result<File> {
        self.child(name, Kind::File, Action::Create)
            .map(|(file, _)| file)
    }

    pub(crate) fn reader(&self, name: &str) -> io::Result<File> {
        self.child(name, Kind::File, Action::Open)
            .map(|(file, _)| file)
    }

    // Session files inherit their directory ACL, unlike uploads. Keep the
    // same relative open, reparse, spelling and single-link checks.
    pub(crate) fn transcript(&self, name: &str) -> io::Result<File> {
        self.child(name, Kind::File, Action::ReadTranscript)
            .map(|(file, _)| file)
    }

    pub(crate) fn file_size(&self, name: &str) -> io::Result<u64> {
        self.child(name, Kind::File, Action::Open)
            .map(|(_, size)| size)
    }

    // Directory handles cannot be flushed like file handles on Windows.
    pub(crate) fn sync(&self) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn publish_file(&self, from: &str, to: &str) -> io::Result<()> {
        self.rename(from, to, Kind::File)
    }

    pub(crate) fn publish(&self, from: &str, to: &str) -> io::Result<()> {
        self.rename(from, to, Kind::Directory)
    }

    fn rename(&self, from: &str, to: &str, kind: Kind) -> io::Result<()> {
        component(to)?;
        if from.eq_ignore_ascii_case(to) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (source, _) = self.child(from, kind, Action::MoveOrRemove)?;
        let name: Vec<_> = to.encode_utf16().collect();
        let bytes = size_of_val(name.as_slice());
        // Pointer-aligned storage including the variable-length FileName. Zero
        // initialization leaves ReplaceIfExists false. No destination probe.
        let len = size_of::<FILE_RENAME_INFORMATION>() + bytes;
        let mut buffer = vec![0_usize; len.div_ceil(size_of::<usize>())];
        let rename = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
        let mut block = IO_STATUS_BLOCK::default();
        // SAFETY: the allocation holds the header and all counted UTF-16 bytes;
        // both handles and the input buffer live through the synchronous rename.
        let status = unsafe {
            (*rename).RootDirectory = self.file.as_raw_handle();
            (*rename).FileNameLength = bytes as u32;
            ptr::copy_nonoverlapping(
                name.as_ptr(),
                ptr::addr_of_mut!((*rename).FileName).cast(),
                name.len(),
            );
            NtSetInformationFile(
                source.as_raw_handle(),
                &mut block,
                rename.cast(),
                len as u32,
                FileRenameInformation,
            )
        };
        check(status)
    }

    pub(crate) fn unlink(&self, name: &str) -> io::Result<()> {
        self.remove(name, Kind::File)
    }

    pub(crate) fn rmdir(&self, name: &str) -> io::Result<()> {
        self.remove(name, Kind::Directory)
    }

    fn remove(&self, name: &str, kind: Kind) -> io::Result<()> {
        let (target, _) = self.child(name, kind, Action::MoveOrRemove)?;
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: delete only the checked handle. NTFS rejects nonempty directories.
        let ok = unsafe {
            SetFileInformationByHandle(
                target.as_raw_handle(),
                FileDispositionInfo,
                ptr::from_ref(&disposition).cast(),
                size_of_val(&disposition) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn names(&self) -> io::Result<Vec<String>> {
        self.names_up_to(usize::MAX)
    }

    pub(crate) fn names_up_to(&self, limit: usize) -> io::Result<Vec<String>> {
        // FILE_NAMES_INFORMATION with room for one maximum-length NTFS name.
        #[repr(C)]
        struct Entry {
            next: u32,
            index: u32,
            bytes: u32,
            name: [u16; 255],
        }
        let _scan = self.scan.lock().map_err(|_| io::ErrorKind::Other)?;
        let mut names = Vec::new();
        let mut restart = true;
        loop {
            if names.len() == limit {
                return Ok(names);
            }
            let mut block = IO_STATUS_BLOCK::default();
            let mut entry = Entry {
                next: 0,
                index: 0,
                bytes: 0,
                name: [0; 255],
            };
            // SAFETY: synchronous directory handle, one aligned writable record,
            // no callback or filter. Restart only on the first query of a scan.
            let status = unsafe {
                NtQueryDirectoryFile(
                    self.file.as_raw_handle(),
                    ptr::null_mut(),
                    None,
                    ptr::null(),
                    &mut block,
                    ptr::from_mut(&mut entry).cast(),
                    size_of::<Entry>() as u32,
                    FileNamesInformation,
                    /*returnsingleentry*/ true,
                    ptr::null(),
                    restart,
                )
            };
            if status == STATUS_NO_MORE_FILES {
                return Ok(names);
            }
            check(status)?;
            restart = false;
            if entry.bytes == 0
                || !entry.bytes.is_multiple_of(2)
                || entry.bytes as usize > size_of_val(&entry.name)
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let name = String::from_utf16(&entry.name[..entry.bytes as usize / 2])
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if name != "." && name != ".." {
                names.push(name);
            }
        }
    }
}

fn acquire(
    parent: Option<&File>,
    name: &str,
    kind: Kind,
    action: Action,
) -> io::Result<(File, u64)> {
    let mut wide: Vec<_> = name.encode_utf16().collect();
    let bytes =
        u16::try_from(size_of_val(wide.as_slice())).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut counted = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: wide.as_mut_ptr(),
    };
    let owner = (action == Action::Create)
        .then(OwnerOnly::new)
        .transpose()?;
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.map_or(ptr::null_mut(), AsRawHandle::as_raw_handle),
        ObjectName: &mut counted,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: owner
            .as_ref()
            .map_or(ptr::null(), |o| o.attributes().lpSecurityDescriptor.cast()),
        SecurityQualityOfService: ptr::null_mut(),
    };
    let mut access = match kind {
        Kind::Home => FILE_READ_ATTRIBUTES | FILE_TRAVERSE | FILE_LIST_DIRECTORY | SYNCHRONIZE,
        Kind::Directory => FILE_GENERIC_READ | FILE_TRAVERSE,
        Kind::File => FILE_GENERIC_READ,
    };
    if action == Action::MoveOrRemove {
        access |= DELETE;
    } else if kind == Kind::File && action == Action::Create {
        access |= FILE_GENERIC_WRITE;
    }
    let (options, share) = match kind {
        Kind::File if action == Action::ReadTranscript => (
            FILE_NON_DIRECTORY_FILE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        ),
        Kind::File => (FILE_NON_DIRECTORY_FILE, 0),
        Kind::Home | Kind::Directory => (FILE_DIRECTORY_FILE, FILE_SHARE_READ | FILE_SHARE_WRITE),
    };
    let mut block = IO_STATUS_BLOCK::default();
    let mut handle = ptr::null_mut();
    // SAFETY: parent, name and optional protected descriptor remain live for
    // this synchronous operation. FILE_CREATE is strictly create-new.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut block,
            ptr::null(),
            0,
            share,
            if owner.is_some() {
                FILE_CREATE
            } else {
                FILE_OPEN
            },
            options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    check(status)?;
    // SAFETY: NtCreateFile returned a new, owned synchronous handle.
    let file = unsafe { File::from_raw_handle(handle) };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file is open and info is writable for the complete structure.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != (kind != Kind::File)
        || (kind == Kind::File && info.nNumberOfLinks != 1)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if kind != Kind::Home && action != Action::ReadTranscript {
        verify_upload(&file)?;
    }
    if parent.is_some() && action != Action::Create {
        verify_spelling(&file, name)?;
    }
    let size = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    Ok((file, size))
}

fn check(status: i32) -> io::Result<()> {
    if status != 0 {
        // SAFETY: status came from the synchronous NT call.
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    Ok(())
}

fn component(name: &str) -> io::Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(*prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    });
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || device
        || name.chars().any(|c| c < ' ' || r#"\/:*?"<>|"#.contains(c))
        || name.encode_utf16().count() > 255
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

/// Resolve just the drive. Reject SUBST paths, shares and device namespaces;
/// open the volume itself so no ancestor can hide inside the drive mapping.
fn local_root(drive: u8) -> io::Result<String> {
    let drive = [u16::from(drive), u16::from(b':'), 0];
    let mut mapping = [0; 256];
    // SAFETY: terminated input and writable output measured in UTF-16 units.
    if unsafe { QueryDosDeviceW(drive.as_ptr(), mapping.as_mut_ptr(), mapping.len() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = mapping
        .iter()
        .position(|&c| c == 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    let device = String::from_utf16(&mapping[..end]).map_err(|_| io::ErrorKind::InvalidData)?;
    let number = device
        .strip_prefix(r"\Device\HarddiskVolume")
        .ok_or(io::ErrorKind::Unsupported)?;
    if number.is_empty() || !number.bytes().all(|c| c.is_ascii_digit()) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(format!(r"{device}\"))
}

fn require_ntfs(file: &File) -> io::Result<()> {
    let mut fs = [0; 32];
    // SAFETY: only the filesystem name is requested; all other outputs are optional.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if !fs[..5].iter().copied().eq("NTFS\0".encode_utf16()) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

/// In particular an 8.3 alias must never authorize deletion of another name.
fn verify_spelling(file: &File, expected: &str) -> io::Result<()> {
    let mut path = vec![0; 260];
    loop {
        // SAFETY: open handle and writable buffer measured in UTF-16 units.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                VOLUME_NAME_NT,
            )
        } as usize;
        if count == 0 {
            return Err(io::Error::last_os_error());
        }
        if count < path.len() {
            path.truncate(count);
            break;
        }
        path.resize(count + 1, 0);
    }
    let leaf = path
        .rsplit(|&c| c == u16::from(b'\\'))
        .next()
        .unwrap_or_default();
    let actual = String::from_utf16(leaf).map_err(|_| io::ErrorKind::InvalidData)?;
    if actual != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
