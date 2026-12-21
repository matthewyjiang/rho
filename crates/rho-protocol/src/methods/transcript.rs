//! A direct frontend downloads a saved conversation, never a file by path.

use std::fmt;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;
use crate::{ErrorCode, RpcError};

pub const SESSION_EXPORT_BEGIN: &str = "rho/session/export/begin";
pub const SESSION_EXPORT_READ: &str = "rho/session/export/read";
pub const SESSION_EXPORT_CLOSE: &str = "rho/session/export/close";

/// Decoded bytes. Use the same bulk quantum as session uploads, well below
/// the line limit even after base64 and the JSON envelope.
pub const TRANSCRIPT_CHUNK_BYTES: usize = 256 * 1024;
/// No more than a session's attachment allowance, even after escaping.
pub const TRANSCRIPT_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Equality check on the daemon's exact workspace, not a path to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionWorkspaceDigest(pub [u8; 32]);

#[cfg(not(target_family = "wasm"))]
impl SessionWorkspaceDigest {
    /// Use the unmodified workspace from the session's attach or observe answer.
    pub fn of(workspace: &str) -> Self {
        use sha2::{Digest, Sha256};
        Self(Sha256::digest(workspace.as_bytes()).into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptFormat {
    Html,
    Markdown,
    Json,
}

/// All choices are explicit. No preset or destination crosses the wire.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionExportBeginParams {
    pub session: SessionId,
    pub workspace_sha256: SessionWorkspaceDigest,
    pub format: TranscriptFormat,
    pub include_images: bool,
    pub include_tools: bool,
    pub include_timestamps: bool,
}

/// Names a reservation only on the connection that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionExportId(pub(crate) u64);

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SessionExportBeginResponse {
    pub transfer: SessionExportId,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionExportReadParams {
    pub transfer: SessionExportId,
    /// The number of decoded bytes received so far, starting at zero.
    pub offset: u64,
}

/// SHA-256 of all decoded bytes, in order. Only this receipt marks success.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptReceipt {
    pub bytes: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SessionExportReadResponse {
    pub transfer: SessionExportId,
    pub offset: u64,
    pub data: TranscriptBytes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<TranscriptReceipt>,
}

/// A bounded base64 payload. Never print the contents in diagnostics.
#[derive(Clone, JsonSchema)]
#[schemars(with = "String")]
pub struct TranscriptBytes(Vec<u8>);

impl TranscriptBytes {
    pub fn new(data: Vec<u8>) -> Result<Self, TranscriptFailure> {
        if data.len() > TRANSCRIPT_CHUNK_BYTES {
            return Err(TranscriptFailure::Limit {
                budget: TranscriptBudget::ChunkBytes,
                asked: data.len() as u64,
                limit: TRANSCRIPT_CHUNK_BYTES as u64,
            });
        }
        Ok(Self(data))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for TranscriptBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TranscriptBytes([redacted])")
    }
}

impl Serialize for TranscriptBytes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for TranscriptBytes {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let data = String::deserialize(deserializer)?;
        if data.len() > TRANSCRIPT_CHUNK_BYTES.div_ceil(3) * 4 {
            return Err(D::Error::custom("transcript chunk too long"));
        }
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| D::Error::custom("invalid transcript encoding"))?;
        Self::new(bytes).map_err(|_| D::Error::custom("transcript chunk too long"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionExportCloseParams {
    pub transfer: SessionExportId,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct SessionExportCloseResponse {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptBudget {
    ChunkBytes,
    OutputBytes,
    SourceBytes,
    Entries,
    ConcurrentExports,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Typed data for [`ErrorCode::SessionExportFailed`]. A failed transfer
/// never resumes; discard its bytes and start a fresh export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptFailure {
    Limit {
        budget: TranscriptBudget,
        asked: u64,
        limit: u64,
    },
    Interrupted,
    InvalidOffset,
    Unavailable,
    Render,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl From<TranscriptFailure> for RpcError {
    fn from(failure: TranscriptFailure) -> Self {
        Self::new(
            ErrorCode::SessionExportFailed,
            "could not export transcript",
        )
        .with_data(serde_json::json!(failure))
    }
}
