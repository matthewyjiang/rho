//! Choose all names before staging so the links and the files agree.
use std::{collections::HashSet, path::Path};

use rho_protocol::{
    methods::NamedUploadFile, HostPath, RpcError, UploadBudget, UploadFinishResponse,
    UploadedAttachment,
};
use unicase::UniCase;
use unicode_normalization::UnicodeNormalization;

use super::{check, invalid};

pub(super) fn receipt(
    target: &Path,
    entries: &[NamedUploadFile],
) -> Result<(UploadFinishResponse, Vec<UploadedAttachment>), RpcError> {
    // Reserve every numbered fallback first: a suggestion may be a later slot's name.
    let mut used = HashSet::new();
    let mut files = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let mut name = format!("{index:08x}");
        if let Some(extension) = &entry.extension {
            check(
                UploadBudget::ExtensionBytes,
                extension.len() as u64,
                255 - name.len() as u64 - 1,
            )?;
            name.push('.');
            name.push_str(extension);
        }
        used.insert(UniCase::new(name.clone()));
        files.push(link(target, &name, entry.bytes).ok_or_else(invalid)?);
    }
    let numbered = UploadFinishResponse { files };
    if !entries.iter().any(|entry| entry.name.is_some()) {
        numbered.check_size()?;
        return Ok((numbered, Vec::new()));
    }
    let mut named = numbered.clone();
    for (entry, slot) in entries.iter().zip(&mut named.files) {
        let Some(name) = entry.name.as_deref() else {
            continue;
        };
        if name.len() > 255
            || name.trim() != name
            || name.starts_with('.')
            || name.chars().any(char::is_control)
            || rho_sessions::session::uploads::validate_component(name).is_err()
        {
            continue;
        }
        let key = UniCase::new(name.nfc().collect::<String>());
        // The chosen path must also fit Win32 MAX_PATH including its terminating NUL.
        if target.join(name).to_string_lossy().encode_utf16().count() >= 260 || !used.insert(key) {
            continue;
        }
        if let Some(file) = link(target, name, entry.bytes) {
            *slot = file;
        }
    }
    if named.check_size().is_ok() {
        return Ok((named, numbered.files));
    }
    numbered.check_size()?;
    Ok((numbered, Vec::new()))
}

fn link(target: &Path, name: &str, bytes: u64) -> Option<UploadedAttachment> {
    let path = target.join(name);
    let raw = path.to_str()?;
    let attachment = UploadedAttachment::new(HostPath::new(raw), bytes).ok()?;
    let native = url::Url::parse(&attachment.uri).ok()?.to_file_path().ok()?;
    (native == path).then_some(attachment)
}

// The volume may also equate names we did not, for example through a short alias.
pub(super) fn create(
    dir: &rho_sessions::session::uploads::Dir,
    slot: &mut UploadedAttachment,
    fallback: Option<&UploadedAttachment>,
) -> Result<std::fs::File, RpcError> {
    let name = super::filename(slot)?;
    match dir.file(name) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let numbered = fallback
                .filter(|other| other.path != slot.path)
                .ok_or_else(|| super::storage_error(error))?;
            let file = dir
                .file(super::filename(numbered)?)
                .map_err(super::storage_error)?;
            slot.clone_from(numbered);
            Ok(file)
        }
        Err(error) => Err(super::storage_error(error)),
    }
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
