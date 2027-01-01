use std::{
    fs,
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    path::Path,
};

use same_file::Handle;

use super::{SESSION_VERSION, SUPPORTED_SESSION_VERSIONS};

/// Sync the single version digit before appending anything older readers
/// cannot decode. A crash between the two leaves the old records valid in
/// either format. Keep O_APPEND on the record even during the upgrade:
/// another open of this session can append between the sync and our save.
pub(super) fn sync_version(path: &Path, append: &fs::File) -> anyhow::Result<()> {
    // On Linux even a positioned write on an append handle would land at EOF.
    let mut header_file =
        Handle::from_file(fs::File::options().read(true).write(true).open(path)?)?;
    anyhow::ensure!(
        header_file == Handle::from_file(append.try_clone()?)?,
        "session file replaced during header upgrade"
    );
    let file = header_file.as_file_mut();
    let mut line = String::new();
    BufReader::new(&mut *file).read_line(&mut line)?;
    let mut header: serde_json::Value = serde_json::from_str(&line)?;
    let old = header["version"]
        .as_u64()
        .filter(|v| SUPPORTED_SESSION_VERSIONS.contains(v))
        .ok_or_else(|| anyhow::anyhow!("invalid session version"))?;
    if old != u64::from(SESSION_VERSION) {
        #[derive(serde::Deserialize)]
        struct Header<'a> {
            #[serde(borrow)]
            version: &'a serde_json::value::RawValue,
        }
        let raw = serde_json::from_str::<Header<'_>>(&line)?.version.get();
        let offset = raw.as_ptr() as usize - line.as_ptr() as usize;
        let digit = SESSION_VERSION.to_string();
        anyhow::ensure!(
            digit.len() == 1 && raw.len() == 1,
            "session version cannot be updated in place"
        );
        line.replace_range(offset..offset + 1, &digit);
        header["version"] = SESSION_VERSION.into();
        anyhow::ensure!(
            serde_json::from_str::<serde_json::Value>(&line)? == header,
            "session header changed beyond the version"
        );
        file.seek(SeekFrom::Start(offset as u64))?;
        file.write_all(digit.as_bytes())?;
    }
    file.sync_data()?;
    Ok(())
}
