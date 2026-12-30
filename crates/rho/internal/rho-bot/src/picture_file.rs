//! Each save writes a fresh file. Only the bot record makes it current.

use std::{
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
};

use rho_protocol::BotPicture;
use uuid::Uuid;

use super::{record::Identity, service::Refused};

fn path(identity: &Identity, id: Uuid) -> PathBuf {
    identity.file.with_extension(format!("{id}.png"))
}

#[must_use = "keep the picture once its id is saved in the bot record"]
pub(super) struct Staged {
    id: Uuid,
    pending: Option<PathBuf>,
}

impl Staged {
    pub(super) fn id(&self) -> Uuid {
        self.id
    }

    pub(super) fn keep(mut self) {
        self.pending = None;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(path) = &self.pending {
            unlink(path);
        }
    }
}

pub(super) fn stage(identity: &Identity, png: &BotPicture) -> Result<Staged, Refused> {
    validate(png.as_bytes())?;
    let id = Uuid::new_v4();
    let file = path(identity, id);
    rho_atomic_file::write_bytes_atomically(&file, png.as_bytes())
        .map_err(|error| Refused::Picture(format!("could not save the bot picture: {error}")))?;
    Ok(Staged {
        id,
        pending: Some(file),
    })
}

pub(super) fn read(identity: &Identity, id: Uuid) -> Result<Vec<u8>, Refused> {
    let mut bytes = Vec::new();
    fs::File::open(path(identity, id))
        .and_then(|file| {
            file.take(BotPicture::MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|error| Refused::Picture(format!("could not read the bot picture: {error}")))?;
    validate(&bytes)?;
    Ok(bytes)
}

pub(super) fn remove(identity: &Identity, id: Uuid) {
    unlink(&path(identity, id));
}

/// After all records loaded successfully, before the first save, recover files
/// left by a crash on either side of a record commit.
pub(super) fn collect(dir: &Path, bots: Vec<super::Bots>) {
    let kept: std::collections::HashSet<_> = bots
        .iter()
        .filter_map(|bot| {
            let id = bot.state().record.bot.as_ref()?.picture?;
            Some(path(&bot.0.identity, id))
        })
        .collect();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some((bot, image)) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".png"))
            .and_then(|s| s.split_once('.'))
        else {
            continue;
        };
        let owned = bot == "bot"
            || bot
                .strip_prefix("bot-")
                .is_some_and(|id| super::canonical_id(id).is_ok());
        if owned && super::canonical_id(image).is_ok() && !kept.contains(&entry.path()) {
            unlink(&entry.path());
        }
    }
}

fn unlink(path: &Path) {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(%error, path = %path.display(), "could not remove the bot picture");
        }
        Ok(()) | Err(_) => {}
    }
}

fn validate(bytes: &[u8]) -> Result<(), Refused> {
    if bytes.len() > BotPicture::MAX_BYTES {
        return Err(Refused::Picture(format!(
            "the bot picture can be at most {} KiB, got at least {} bytes",
            BotPicture::MAX_BYTES / 1024,
            bytes.len()
        )));
    }

    let mut input = Cursor::new(bytes);
    let mut options = png::DecodeOptions::default();
    options.set_ignore_adler32(false);
    options.set_skip_ancillary_crc_failures(false);
    let mut decoder = png::Decoder::new_with_options(&mut input, options);
    let invalid = |error| {
        Refused::Picture(format!(
            "expected a 256 x 256 PNG, got {} bytes that could not be decoded: {error}",
            bytes.len()
        ))
    };
    let (width, height) = decoder.read_header_info().map_err(invalid)?.size();
    if (width, height) != (256, 256) {
        return Err(Refused::Picture(format!(
            "expected a 256 x 256 PNG, got {width} x {height}"
        )));
    }
    let mut reader = decoder.read_info().map_err(invalid)?;
    if reader.info().animation_control.is_some() {
        return Err(Refused::Picture(
            "expected a still PNG, got an animated PNG".into(),
        ));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| Refused::Picture("the decoded bot picture is too large".into()))?;
    reader.next_frame(&mut vec![0; size]).map_err(invalid)?;
    reader.finish().map_err(invalid)?;
    if input.position() != bytes.len() as u64 {
        return Err(Refused::Picture("got extra data after the PNG".into()));
    }
    Ok(())
}
