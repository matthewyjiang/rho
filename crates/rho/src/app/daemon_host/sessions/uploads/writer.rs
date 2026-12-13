//! Blocking side of one upload. A reservation outlives both its file and
//! staging directory. Disk accounting never takes the reader's batch lock.
use std::{
    fs::File,
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

use rho_protocol::{
    HostPath, RpcError, UploadBeginParams, UploadBudget, UploadDigest, UploadFinishParams,
    UploadFinishResponse, UploadId, UploadWriteParams, UploadedAttachment,
};
use sha2::{Digest, Sha256};

use super::{check, invalid, storage_error, Batch, Sessions};
use crate::session::uploads::{Owner, Staging};

pub(super) const CHUNK: u32 = 256 * 1024;
pub(super) const WRITERS: u64 = 4;
const SESSION_BYTES: u64 = 512 * 1024 * 1024;
const STORAGE_BYTES: u64 = 2 * SESSION_BYTES;
const FILES: u64 = 4096;

#[derive(Default, Clone)]
pub(super) struct Reservations {
    active: Arc<Mutex<Vec<Claim>>>,
}

struct Claim {
    id: UploadId,
    owner: Owner,
    bytes: u64,
}

struct Reserved {
    reservations: Reservations,
    id: UploadId,
}

impl Drop for Reserved {
    fn drop(&mut self) {
        self.reservations
            .active
            .lock()
            .unwrap()
            .retain(|claim| claim.id != self.id);
    }
}

impl Reservations {
    fn reserve(
        &self,
        home: &Path,
        owner: Owner,
        id: &UploadId,
        params: &UploadBeginParams,
    ) -> Result<Reserved, RpcError> {
        let mut active = self.active.lock().unwrap();
        let disk = fs2::statvfs(owner.path(home)).map_err(storage_error)?;
        let block = disk.allocation_granularity().max(4096);
        // Round data up separately; count directory entries and inodes even
        // for empty files. Leave another full session for non-upload writes.
        let charge = |size: u64| size.div_ceil(block).saturating_add(1).saturating_mul(block);
        let asked = params
            .files
            .iter()
            .fold(charge(0), |total, f| total.saturating_add(charge(f.bytes)));
        let stored = owner.usage(home, charge).map_err(storage_error)?;
        let reserved: u64 = active
            .iter()
            .filter(|claim| claim.owner == owner)
            .map(|claim| claim.bytes)
            .sum();
        check(
            UploadBudget::SessionBytes,
            asked,
            SESSION_BYTES
                .saturating_sub(stored.session)
                .saturating_sub(reserved),
        )?;
        let all: u64 = active.iter().map(|claim| claim.bytes).sum();
        let available = disk
            .available_space()
            .saturating_sub(SESSION_BYTES)
            .min(STORAGE_BYTES.saturating_sub(stored.total));
        check(
            UploadBudget::StorageBytes,
            asked,
            available.saturating_sub(all),
        )?;
        active.push(Claim {
            id: id.clone(),
            owner,
            bytes: asked,
        });
        Ok(Reserved {
            reservations: self.clone(),
            id: id.clone(),
        })
    }
}

pub(super) struct Writer {
    file: Option<File>,
    staging: Staging,
    _reserved: Reserved,
    response: UploadFinishResponse,
    digests: Vec<UploadDigest>,
    cancelled: rho_sdk::CancellationToken,
    hash: Sha256,
    offset: u64,
}

impl Writer {
    pub(super) fn begin(
        sessions: &Sessions,
        batch: &Batch,
        params: UploadBeginParams,
    ) -> Result<Self, RpcError> {
        params.total_bytes()?;
        check(UploadBudget::Files, params.files.len() as u64, FILES)?;
        let home = &sessions.rho_home;
        let owner = batch.session.upload_owner();
        let path = owner.path(home);
        let dir = owner.directory(home).map_err(storage_error)?;
        let reserved = sessions
            .uploads
            .storage
            .reserve(home, owner, &batch.id, &params)?;
        let target = path.join(batch.id.as_str());
        let mut files = Vec::with_capacity(params.files.len());
        for (index, descriptor) in params.files.into_iter().enumerate() {
            let mut name = format!("{index:08x}");
            if let Some(extension) = descriptor.extension {
                name.push('.');
                name.push_str(&extension);
            }
            check(UploadBudget::BodyBytes, name.len() as u64, 255)?;
            let path = target.join(name);
            let raw = path.to_str().ok_or_else(invalid)?;
            let attachment = UploadedAttachment::new(HostPath::new(raw), descriptor.bytes)?;
            let native = url::Url::parse(&attachment.uri)
                .map_err(|_| invalid())?
                .to_file_path()
                .map_err(|_| invalid())?;
            if native != path {
                return Err(invalid());
            }
            files.push(attachment);
        }
        let response = UploadFinishResponse { files };
        response.check_size()?;
        let staging = Staging::create(dir, batch.id.as_str()).map_err(storage_error)?;
        let mut writer = Self {
            file: None,
            staging,
            _reserved: reserved,
            response,
            digests: vec![],
            cancelled: batch.cancelled.clone(),
            hash: Sha256::new(),
            offset: 0,
        };
        writer.advance()?;
        Ok(writer)
    }

    /// Open only the next file. Empty slots consume a digest, not a write.
    fn advance(&mut self) -> Result<(), RpcError> {
        while let Some(slot) = self.response.files.get(self.digests.len()) {
            if self.cancelled.is_cancelled() {
                return Err(invalid());
            }
            if self.file.is_none() {
                let name = filename(slot)?;
                self.file = Some(self.staging.files().file(name).map_err(storage_error)?);
            }
            if self.offset != slot.bytes {
                break;
            }
            self.file
                .take()
                .expect("current file")
                .sync_all()
                .map_err(storage_error)?;
            self.digests.push(UploadDigest::from(<[u8; 32]>::from(
                self.hash.finalize_reset(),
            )));
            self.offset = 0;
        }
        Ok(())
    }

    pub(super) fn write(&mut self, params: UploadWriteParams) -> Result<u64, RpcError> {
        let data = params.data.as_bytes();
        check(
            UploadBudget::ChunkBytes,
            data.len() as u64,
            u64::from(CHUNK),
        )?;
        let index = self.digests.len();
        let slot = self.response.files.get(index).ok_or_else(invalid)?;
        let next = self
            .offset
            .checked_add(data.len() as u64)
            .ok_or_else(invalid)?;
        if params.file as usize != index || params.offset != self.offset || next > slot.bytes {
            return Err(invalid());
        }
        self.file
            .as_mut()
            .ok_or_else(invalid)?
            .write_all(data)
            .map_err(storage_error)?;
        self.hash.update(data);
        self.offset = next;
        self.advance()?;
        Ok(next)
    }

    pub(super) fn verify(&self, params: UploadFinishParams) -> Result<(), RpcError> {
        if self.digests.len() != self.response.files.len() || params.sha256 != self.digests {
            return Err(invalid());
        }
        let dir = self.staging.files();
        if dir.names().map_err(storage_error)?.len() != self.digests.len() {
            return Err(invalid());
        }
        for slot in &self.response.files {
            if dir.file_size(filename(slot)?).map_err(storage_error)? != slot.bytes {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(super) fn publish(self) -> Result<UploadFinishResponse, RpcError> {
        self.staging.publish().map_err(storage_error)?;
        Ok(self.response)
    }
}

fn filename(slot: &UploadedAttachment) -> Result<&str, RpcError> {
    Path::new(slot.path.as_str())
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)
}
