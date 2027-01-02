//! The portable guest-v1 pack is data only. Never extract names to disk.

use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::Path,
};

use anyhow::ensure;
use bytes::Bytes;
use flate2::bufread::GzDecoder;
use zip::{CompressionMethod, ZipArchive};

pub(super) const NAME: &str = "rho-ui-guest-v1.zip";
pub(super) const FILES: [&str; 11] = [
    "index.html",
    "rho-ui.js",
    "rho-ui_bg.wasm",
    "fonts/NotoSans-Regular.ttf",
    "fonts/NotoSans-Bold.ttf",
    "fonts/NotoSans-Italic.ttf",
    "fonts/NotoSans-BoldItalic.ttf",
    "fonts/JetBrainsMonoNerdFont-Regular.ttf",
    "fonts/JetBrainsMonoNerdFont-Bold.ttf",
    "fonts/JetBrainsMonoNerdFont-Italic.ttf",
    "fonts/JetBrainsMonoNerdFont-BoldItalic.ttf",
];

/// The largest pack rho reads, or downloads.
pub(super) const MAX_PACK: u64 = 64 << 20;

pub(super) struct Pack(HashMap<&'static str, Bytes>);

impl Pack {
    pub(super) async fn load(home: &Path) -> Result<Self, String> {
        let path = rho_other_agents::paths::state_path(home, "guest").join(NAME);
        tokio::task::spawn_blocking(move || {
            Self::read(&path).map_err(|e| {
                format!(
                    "Install the checksum-verified Rho UI {NAME} at {} on this host: {e}",
                    path.display()
                )
            })
        })
        .await
        .map_err(|_| "Could not load guest pack".to_owned())?
    }

    pub(super) fn read(path: &Path) -> anyhow::Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        const MAX_INFLATED: u64 = 256 << 20;
        ensure!(
            metadata.is_file() && metadata.len() <= MAX_PACK,
            "expected a file of at most {MAX_PACK} bytes, got {} bytes",
            metadata.len()
        );
        let mut archive = ZipArchive::new(file)?;
        ensure!(
            archive.len() == FILES.len() && archive.offset() == 0,
            "expected the eleven guest-v1 files"
        );
        let mut files = HashMap::new();
        let mut left = MAX_INFLATED;
        let mut offset = 0;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            let name = FILES
                .iter()
                .copied()
                .find(|name| file.name_raw().strip_prefix(b"guest-v1/") == Some(name.as_bytes()))
                .ok_or_else(|| anyhow::anyhow!("unknown guest-v1 file"))?;
            // zip indexes by name, so duplicate local records would leave a gap.
            ensure!(
                file.header_start() == offset
                    && file.is_file()
                    && !file.is_symlink()
                    && file.compression() == CompressionMethod::Stored
                    && file.size() == file.compressed_size()
                    && file.size() <= MAX_PACK,
                "invalid stored entry {name}"
            );
            offset = file
                .data_start()
                .and_then(|start| start.checked_add(file.size()))
                .ok_or_else(|| anyhow::anyhow!("invalid entry size"))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            let mut decoder = GzDecoder::new(bytes.as_slice());
            let size = io::copy(&mut decoder.by_ref().take(left + 1), &mut io::sink())?;
            ensure!(size > 0 && size <= left && decoder.into_inner().is_empty(), "expected a single nonempty gzip stream for {name}, total limit {MAX_INFLATED} bytes");
            left -= size;
            ensure!(
                files.insert(name, Bytes::from(bytes)).is_none(),
                "duplicate guest file"
            );
        }
        ensure!(
            offset == archive.central_directory_start(),
            "unexpected records in guest pack"
        );
        Ok(Self(files))
    }

    pub(super) fn get(&self, path: &str) -> Option<(&'static str, Bytes)> {
        let (name, mime) = match path {
            "/guest" => ("index.html", "text/html; charset=utf-8"),
            "/rho-ui.js" => ("rho-ui.js", "text/javascript; charset=utf-8"),
            "/rho-ui_bg.wasm" => ("rho-ui_bg.wasm", "application/wasm"),
            _ if path.starts_with("/fonts/") => (&path[1..], "font/ttf"),
            _ => return None,
        };
        Some((mime, self.0.get(name)?.clone()))
    }
}
