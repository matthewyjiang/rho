//! Keep the old copy until publication succeeds. A concurrently created
//! destination is never overwritten, even on rollback.
use super::{ensure_vacant, tree, verify_copy, Action, Receipt, Root, STALE};
use crate::extensions::grant::Grant;
use anyhow::{bail, ensure, Context, Result};
use rho_atomic_file::{create_private_dir, move_to_free_path, write_bytes_atomically};
use std::{fs, io::ErrorKind, path::Path};

impl Action {
    pub(super) fn commit(
        &self,
        root: &Root,
        name: &str,
        record: &Receipt,
        destination: &Path,
        approval: Option<&[u8]>,
    ) -> Result<()> {
        let parent = super::checked_parent(root)?;
        let receipt = root.receipt(name);
        let grant = root.grant(name);
        fs::create_dir_all(parent)?;
        // If the host stops between renames, inventory can point to the old
        // copy. Neither staging name is a runnable extension.
        let temp = match self {
            Action::Update(_) => tempfile::Builder::new()
                .prefix(super::UPDATING)
                .tempdir_in(&root.dir)?,
            Action::Add(_) | Action::Remove => tempfile::tempdir_in(parent)?,
        };
        let stage = temp.path().join(super::STAGED);
        let prepare = |source: &Path| {
            tree::copy(source, &stage)?;
            let (digest, _, definition) = tree::inspect(&stage, record.layout)?;
            ensure!(digest == record.digest, "{STALE}");
            Ok::<_, anyhow::Error>(definition)
        };
        match self {
            Action::Add(package) => {
                prepare(&package.path)?;
                fs::create_dir_all(&root.dir)?;
                ensure!(!root.dir.is_symlink(), "{STALE}");
                ensure_vacant(root, name)?;
                revoke(&grant)?;
                create_private_dir(receipt.parent().context("missing receipt directory")?)?;
                // With both layouts absent under the grant lock, any receipt
                // belongs to a deleted copy or an interrupted installation.
                write_bytes_atomically(&receipt, &serde_json::to_vec(record)?)?;
                if let Err(error) = move_to_free_path(&stage, destination) {
                    fs::remove_file(receipt)?;
                    return Err(error.into());
                }
                Ok(())
            }
            Action::Remove => with_backup(temp, destination, record, "remove", || {
                fs::remove_file(&receipt)?;
                if let Err(error) = revoke(&grant) {
                    write_bytes_atomically(&receipt, &serde_json::to_vec(record)?)?;
                    return Err(error.into());
                }
                Ok(())
            }),
            Action::Update(update) => {
                let definition = prepare(&update.package.path)?;
                let next = update
                    .enabled(root, approval)
                    .then(|| {
                        serde_json::to_vec(&Grant::new(name, record.script_digest, definition))
                    })
                    .transpose()?;
                with_backup(temp, destination, &update.installed, "update", || {
                    // Publish last. The old copy is out of inventory and the
                    // grant can only run the exact script just confirmed.
                    write_bytes_atomically(&receipt, &serde_json::to_vec(record)?)?;
                    let result = set_grant(&grant, next.as_deref())
                        .and_then(|_| move_to_free_path(&stage, destination));
                    if let Err(error) = result {
                        let restored = set_grant(&grant, approval);
                        write_bytes_atomically(&receipt, &serde_json::to_vec(&update.installed)?)?;
                        restored?;
                        return Err(error.into());
                    }
                    Ok(())
                })
            }
        }
    }
}

fn with_backup(
    temp: tempfile::TempDir,
    destination: &Path,
    original: &Receipt,
    verb: &str,
    apply: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let backup = temp.path().join(super::PREVIOUS);
    move_to_free_path(destination, &backup)?;
    let result = verify_copy(&backup, original, destination, verb).and_then(|_| apply());
    if let Err(error) = result {
        if move_to_free_path(&backup, destination).is_err() {
            let saved = temp.keep();
            bail!("could not restore {destination:?}; your copy is at {saved:?}: {error}");
        }
        return Err(error);
    }
    Ok(())
}

fn set_grant(path: &Path, bytes: Option<&[u8]>) -> std::io::Result<()> {
    match bytes {
        Some(data) => write_bytes_atomically(path, data),
        None => revoke(path),
    }
}

fn revoke(grant: &Path) -> std::io::Result<()> {
    match fs::remove_file(grant) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
