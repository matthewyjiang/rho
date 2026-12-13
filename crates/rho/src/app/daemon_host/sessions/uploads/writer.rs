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
    UploadFinishResponse, UploadWriteParams, UploadedAttachment,
};
use sha2::{Digest, Sha256};

use super::{check, invalid, storage_error, Batch, Sessions};
use crate::session::uploads::{Inventory, Owner, Staging};

pub(super) const CHUNK: u32 = 256 * 1024;
pub(super) const WRITERS: u64 = 4;
const SESSION_BYTES: u64 = 512 * 1024 * 1024;
const STORAGE_BYTES: u64 = 2 * SESSION_BYTES;
const FILES: u64 = 4096;

#[derive(Default, Clone)]
pub(super) struct Reservations(Arc<Mutex<Ledger>>);

#[derive(Default)]
struct Ledger {
    inventory: Inventory,
    pending: u64,
}

struct Reserved {
    staging: Staging,
    ledger: Arc<Mutex<Ledger>>,
    owner: Owner,
    bytes: u64,
    published: bool,
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let removed = !self.published
            && match self.staging.rollback() {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(kind = ?error.kind(), "retaining charge for unfinished upload");
                    false
                }
            };
        let mut ledger = self.ledger.lock().unwrap();
        ledger.pending -= self.bytes;
        if removed {
            ledger.inventory.release(&self.owner, self.bytes);
        }
    }
}

impl Reservations {
    fn reserve(
        &self,
        home: &Path,
        owner: Owner,
        params: &UploadBeginParams,
        id: &str,
    ) -> Result<Reserved, RpcError> {
        let mut ledger = self.0.lock().unwrap();
        let disk = fs2::statvfs(home).map_err(storage_error)?;
        let block = disk.allocation_granularity().max(4096);
        // Charge a metadata block per directory and slot even for empty files.
        let charge = |size: u64| size.div_ceil(block).saturating_add(1).saturating_mul(block);
        ledger
            .inventory
            .refresh(home, charge)
            .map_err(storage_error)?;
        let bytes = params
            .files
            .iter()
            .fold(charge(0), |total, f| total.saturating_add(charge(f.bytes)));
        let existing = ledger.inventory.bytes(&owner);
        let directory = if existing.is_some() { 0 } else { charge(0) };
        let asked = bytes.saturating_add(directory);
        check(
            UploadBudget::SessionBytes,
            asked,
            SESSION_BYTES.saturating_sub(existing.unwrap_or_default()),
        )?;
        let available = disk
            .available_space()
            .saturating_sub(SESSION_BYTES)
            .saturating_sub(ledger.pending);
        check(
            UploadBudget::StorageBytes,
            asked,
            available.min(STORAGE_BYTES.saturating_sub(ledger.inventory.total())),
        )?;
        let dir = owner.directory(home).map_err(storage_error)?;
        ledger.inventory.record(owner.clone(), directory);
        let staging = Staging::create(dir, id).map_err(storage_error)?;
        ledger.pending += bytes;
        ledger.inventory.record(owner.clone(), bytes);
        Ok(Reserved {
            staging,
            ledger: Arc::clone(&self.0),
            owner,
            bytes,
            published: false,
        })
    }
}

pub(super) struct Writer {
    file: Option<File>,
    reserved: Reserved,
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
        let workspace =
            crate::paths::canonicalize(&batch.session.workspace).map_err(storage_error)?;
        if path.starts_with(&workspace) || workspace.starts_with(&path) {
            return Err(invalid());
        }
        let target = path.join(batch.id.as_str());
        let mut files = Vec::with_capacity(params.files.len());
        for (index, descriptor) in params.files.iter().enumerate() {
            let mut name = format!("{index:08x}");
            if let Some(extension) = &descriptor.extension {
                // NTFS components allow 255 UTF-16 units, common Unix filesystems
                // 255 bytes. Both count our generated ASCII names identically.
                let limit = 255 - name.len() - 1;
                if extension.len() > limit {
                    return Err(RpcError::new(
                        rho_protocol::ErrorCode::InvalidParams,
                        format!(
                            "upload extension bytes: asked {}, limit {limit}",
                            extension.len()
                        ),
                    ));
                }
                name.push('.');
                name.push_str(extension);
            }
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
        let reserved = sessions
            .uploads
            .storage
            .reserve(home, owner, &params, batch.id.as_str())?;
        let mut writer = Self {
            file: None,
            reserved,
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
                self.file = Some(
                    self.reserved
                        .staging
                        .files()
                        .file(name)
                        .map_err(storage_error)?,
                );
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
        let dir = self.reserved.staging.files();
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

    pub(super) fn publish(mut self) -> Result<UploadFinishResponse, RpcError> {
        self.reserved.staging.publish().map_err(storage_error)?;
        // The rename transferred ownership. Failure to confirm durability
        // withholds the receipt but cannot undo that transfer or its charge.
        self.reserved.published = true;
        self.reserved.staging.sync().map_err(storage_error)?;
        Ok(self.response)
    }
}

fn filename(slot: &UploadedAttachment) -> Result<&str, RpcError> {
    Path::new(slot.path.as_str())
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)
}
