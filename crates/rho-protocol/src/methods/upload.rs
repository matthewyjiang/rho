//! One ordered batch for one live session. Only the daemon chooses paths.

use std::{fmt, io};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{HostPath, SessionId, HOST_STREAM_READ_MAX_BYTES};

pub const HOST_UPLOAD_BEGIN: &str = "rho/host/upload/begin";
pub const HOST_UPLOAD_WRITE: &str = "rho/host/upload/write";
pub const HOST_UPLOAD_FINISH: &str = "rho/host/upload/finish";
pub const HOST_UPLOAD_ABORT: &str = "rho/host/upload/abort";

/// Wire ceiling, not a file size or recommended operating quantum.
pub const UPLOAD_CHUNK_MAX_BYTES: u32 = HOST_STREAM_READ_MAX_BYTES;
/// Reserve the same envelope for a manifest, digest list or result as for a chunk.
pub const UPLOAD_BODY_MAX_BYTES: usize = UPLOAD_CHUNK_MAX_BYTES as usize / 3 * 4;

// A finish has a fixed UUID, then 64 hex digits, quotes and a separator
// per file (except the last separator).
const FINISH_FIXED: usize =
    r#"{"upload":"00000000-0000-0000-0000-000000000000","sha256":[]}"#.len() - 1;
pub const UPLOAD_MAX_FILES: usize = (UPLOAD_BODY_MAX_BYTES - FINISH_FIXED) / 67;

/// A connection-local batch handle, a lowercase hyphenated UUID.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
#[schemars(with = "String")]
pub struct UploadId(String);

impl TryFrom<String> for UploadId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        let valid = id.len() == 36
            && id.bytes().enumerate().all(|(at, b)| {
                if matches!(at, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                }
            });
        valid.then_some(Self(id)).ok_or("invalid upload id")
    }
}

impl UploadId {
    pub(crate) fn in_message(value: &serde_json::Value) -> Option<Self> {
        let id = value.get("upload")?.as_str()?;
        // Admission failures inspect the handle on the reader. Never copy
        // an unbounded string from an otherwise unvalidated message.
        if id.len() != 36 {
            return None;
        }
        Self::try_from(id.to_owned()).ok()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An optional suffix, not a source or destination name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadFile {
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadBeginParams {
    pub session: SessionId,
    pub files: Vec<UploadFile>,
}

impl UploadBeginParams {
    /// Validate the manifest before reserving space or opening a source.
    pub fn total_bytes(&self) -> Result<u64, UploadLimit> {
        validate_manifest(
            &self.session,
            self.files.iter().map(|f| (f.bytes, f.extension.as_deref())),
            self,
        )
    }
}

/// A suggested basename, never a destination path.
/// NEXT_MAJOR(rho-protocol): move name onto UploadFile and remove the separate named manifest and marker.
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct NamedUploadFile {
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl NamedUploadFile {
    /// Describe a file without suggesting a name or extension.
    pub fn new(bytes: u64) -> Self {
        Self {
            bytes,
            extension: None,
            name: None,
        }
    }
}

/// The same begin request with optional names for capable daemons.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct NamedUploadBeginParams {
    pub session: SessionId,
    pub files: Vec<NamedUploadFile>,
}

impl NamedUploadBeginParams {
    /// Begin an upload in the order the files were selected.
    pub fn new(session: SessionId, files: Vec<NamedUploadFile>) -> Self {
        Self { session, files }
    }

    pub fn total_bytes(&self) -> Result<u64, UploadLimit> {
        validate_manifest(
            &self.session,
            self.files.iter().map(|f| (f.bytes, f.extension.as_deref())),
            self,
        )
    }
}

/// Use this marker instead of [`super::UploadBegin`] when supplying names.
#[non_exhaustive]
pub struct NamedUploadBegin;
impl super::Method for NamedUploadBegin {
    const NAME: &'static str = HOST_UPLOAD_BEGIN;
    type Params = NamedUploadBeginParams;
    type Result = UploadBeginResponse;
    fn required_feature(params: &Self::Params) -> Option<super::DaemonFeature> {
        params
            .files
            .iter()
            .any(|file| file.name.is_some())
            .then_some(super::DaemonFeature::UploadNames)
    }
}

fn validate_manifest<'a>(
    session: &SessionId,
    files: impl ExactSizeIterator<Item = (u64, Option<&'a str>)>,
    body: &impl Serialize,
) -> Result<u64, UploadLimit> {
    check_limit(UploadBudget::Files, files.len(), UPLOAD_MAX_FILES)?;
    if session.as_str().is_empty() || files.len() == 0 {
        return Err(UploadLimit::Invalid);
    }
    let mut total = 0u64;
    for (bytes, extension) in files {
        if extension
            .is_some_and(|ext| ext.is_empty() || !ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Err(UploadLimit::Invalid);
        }
        total = total.checked_add(bytes).ok_or(UploadLimit::Overflow)?;
    }
    check_upload_body(body)?;
    Ok(total)
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct UploadBeginResponse {
    pub upload: UploadId,
    pub max_chunk_bytes: u32,
}

/// A nonempty chunk. The encoded and decoded bytes are never debug output.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadWriteParams {
    pub upload: UploadId,
    pub file: u32,
    pub offset: u64,
    pub data: UploadChunk,
}

#[derive(Clone, JsonSchema)]
#[schemars(with = "String")]
pub struct UploadChunk(Vec<u8>);

impl UploadChunk {
    pub fn new(bytes: Vec<u8>) -> Result<Self, UploadLimit> {
        check_limit(
            UploadBudget::ChunkBytes,
            bytes.len(),
            UPLOAD_CHUNK_MAX_BYTES as usize,
        )?;
        if bytes.is_empty() {
            return Err(UploadLimit::Invalid);
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for UploadChunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UploadChunk([redacted])")
    }
}

impl Serialize for UploadChunk {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for UploadChunk {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let data = String::deserialize(deserializer)?;
        if data.len() > UPLOAD_BODY_MAX_BYTES {
            return Err(D::Error::custom("upload chunk too long"));
        }
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| D::Error::custom("invalid upload encoding"))?;
        Self::new(bytes).map_err(D::Error::custom)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct UploadWriteResponse {
    pub next_offset: u64,
}

/// SHA-256 in lowercase hex, one per file, including empty files.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
#[schemars(with = "String")]
pub struct UploadDigest(String);

impl From<[u8; 32]> for UploadDigest {
    fn from(digest: [u8; 32]) -> Self {
        use fmt::Write as _;
        let mut hex = String::with_capacity(64);
        for byte in digest {
            write!(&mut hex, "{byte:02x}").expect("writing to a string");
        }
        Self(hex)
    }
}

impl TryFrom<String> for UploadDigest {
    type Error = &'static str;
    fn try_from(hex: String) -> Result<Self, Self::Error> {
        if hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            Ok(Self(hex))
        } else {
            Err("invalid upload digest")
        }
    }
}

impl fmt::Debug for UploadDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UploadDigest([redacted])")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadFinishParams {
    pub upload: UploadId,
    pub sha256: Vec<UploadDigest>,
}

impl UploadFinishParams {
    pub(crate) fn validate(&self) -> Result<(), UploadLimit> {
        if self.sha256.is_empty() {
            return Err(UploadLimit::Invalid);
        }
        check_limit(UploadBudget::Files, self.sha256.len(), UPLOAD_MAX_FILES)
    }
}

/// A daemon-generated native absolute path and its file URI, not local paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UploadedAttachment {
    pub path: HostPath,
    pub uri: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct UploadFinishResponse {
    pub files: Vec<UploadedAttachment>,
}

impl UploadFinishResponse {
    /// The daemon must check this **before** publishing the directory.
    pub fn check_size(&self) -> Result<(), UploadLimit> {
        check_upload_body(self)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadAbortParams {
    pub upload: UploadId,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UploadAbortResponse {}

/// Only these names can reach diagnostics from remote limit errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UploadBudget {
    Files,
    /// Bytes available for a suffix in a generated file name.
    ExtensionBytes,
    ChunkBytes,
    BodyBytes,
    OutstandingOperations,
    /// Safe storage left after accounting for reservations.
    StorageBytes,
    /// Storage allocated to one session.
    SessionBytes,
    /// Open batches.
    ActiveBatches,
    /// Data operations across all connections.
    ActiveOperations,
}

/// Upload validation and resource limits, free of user-provided strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum UploadLimit {
    #[error("invalid upload parameters")]
    Invalid,
    #[error("upload total exceeds the u64 byte range")]
    Overflow,
    #[error("upload {name:?}: asked {asked}, limit {limit}")]
    Exceeded {
        name: UploadBudget,
        asked: u64,
        limit: u64,
    },
}

// Serde also accepts a struct as a positional sequence. On this wire
// both the envelope and each manifest or result entry must be objects.
pub(crate) fn upload_object(value: &serde_json::Value) -> bool {
    value.is_object()
        && value.get("files").is_none_or(|entries| {
            entries
                .as_array()
                .is_some_and(|items| items.iter().all(serde_json::Value::is_object))
        })
}

pub(crate) fn check_upload_body(body: &impl Serialize) -> Result<(), UploadLimit> {
    #[derive(Default)]
    struct Size(usize);
    impl io::Write for Size {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut size = Size::default();
    serde_json::to_writer(&mut size, body).map_err(|_| UploadLimit::Invalid)?;
    check_limit(UploadBudget::BodyBytes, size.0, UPLOAD_BODY_MAX_BYTES)
}

pub(crate) fn check_limit(
    name: UploadBudget,
    asked: usize,
    limit: usize,
) -> Result<(), UploadLimit> {
    if asked > limit {
        Err(UploadLimit::Exceeded {
            name,
            asked: asked as u64,
            limit: limit as u64,
        })
    } else {
        Ok(())
    }
}

impl UploadedAttachment {
    /// Build the matching local-file URI without interpreting a foreign
    /// native path through the receiving machine's filesystem APIs.
    pub fn new(path: HostPath, bytes: u64) -> Result<Self, UploadLimit> {
        let raw = path.as_str();
        let normalized = match raw.as_bytes() {
            [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => raw.replace('\\', "/"),
            [b'/', ..] => raw[1..].to_owned(),
            _ => return Err(UploadLimit::Invalid),
        };
        let mut uri = url::Url::parse("file:///").expect("file URL");
        {
            let mut segments = uri.path_segments_mut().expect("file path");
            for part in normalized.split('/') {
                if matches!(part, "" | "." | "..") || part.chars().any(char::is_control) {
                    return Err(UploadLimit::Invalid);
                }
                segments.push(part);
            }
        }
        Ok(Self {
            path,
            uri: uri.into(),
            bytes,
        })
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn valid_link(&self) -> bool {
        Self::new(self.path.clone(), self.bytes).is_ok_and(|canonical| canonical.uri == self.uri)
    }
}
