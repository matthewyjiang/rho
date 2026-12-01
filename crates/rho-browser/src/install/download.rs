//! Streams an archive to disk, refusing it as soon as it outgrows its pinned
//! size, and checks its sha256 once it has all arrived.

use super::{Archive, InstallError, Progress};
use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::io::AsyncWriteExt;

pub(super) async fn download(
    client: &reqwest::Client,
    archive: &Archive,
    path: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<(), InstallError> {
    let failed = |source| InstallError::Download {
        url: archive.url.clone(),
        source,
    };
    let mut response = client
        .get(&archive.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(failed)?;
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(|source| InstallError::io(path, source))?;
    let mut digest = Sha256::new();
    let mut downloaded = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        downloaded += chunk.len() as u64;
        if downloaded > archive.size {
            return Err(InstallError::TooLarge {
                url: archive.url.clone(),
                limit: archive.size,
            });
        }
        digest.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|source| InstallError::io(path, source))?;
        progress(Progress {
            downloaded,
            total: archive.size,
        });
    }
    file.sync_all()
        .await
        .map_err(|source| InstallError::io(path, source))?;
    if downloaded != archive.size {
        return Err(InstallError::SizeMismatch {
            url: archive.url.clone(),
            expected: archive.size,
            actual: downloaded,
        });
    }
    let actual = hex::encode(digest.finalize());
    if actual != archive.sha256 {
        return Err(InstallError::ChecksumMismatch {
            url: archive.url.clone(),
            expected: archive.sha256.clone(),
            actual,
        });
    }
    Ok(())
}
