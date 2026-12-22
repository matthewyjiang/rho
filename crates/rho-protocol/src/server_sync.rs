//! Decoding and running `rho/sync/*` calls for [`crate::Service`]. Kept
//! apart from [`crate::server_calls`] so sync's methods sit behind one
//! [`crate::server_calls::ServiceCall`] variant.

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_calls::{answer, Answer},
    server_codec::decode_params,
    ErrorCode, RpcError,
};

/// A `rho/sync/*` request whose params decoded.
pub(crate) enum SyncCall {
    Recipient(SyncRecipientParams),
    Export(SyncExportParams),
    Compare(SyncCompareParams),
    ImportKeys(SyncImportKeysParams),
    Status(SyncStatusParams),
    Revert(SyncRevertParams),
    Discard(SyncDiscardParams),
}

impl SyncCall {
    /// What every sync method's name starts with.
    pub(crate) const PREFIX: &str = "rho/sync/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            SYNC_RECIPIENT => decode_params::<SyncRecipient>(params).map(Self::Recipient),
            SYNC_EXPORT => decode_params::<SyncExport>(params).map(Self::Export),
            SYNC_COMPARE => decode_params::<SyncCompare>(params).map(Self::Compare),
            SYNC_IMPORT_KEYS => decode_params::<SyncImportKeys>(params).map(Self::ImportKeys),
            SYNC_STATUS => decode_params::<SyncStatus>(params).map(Self::Status),
            SYNC_REVERT => decode_params::<SyncRevert>(params).map(Self::Revert),
            SYNC_DISCARD => decode_params::<SyncDiscard>(params).map(Self::Discard),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Starts the call, returning its [`Answer`].
    pub(crate) fn run<Svc: Service>(self, service: &Svc) -> Answer<'_> {
        match self {
            Self::Recipient(params) => {
                answer::<SyncRecipient, _>(|| service.sync_recipient(params))
            }
            Self::Export(params) => answer::<SyncExport, _>(|| service.sync_export(params)),
            Self::Compare(params) => answer::<SyncCompare, _>(|| service.sync_compare(params)),
            Self::ImportKeys(params) => {
                answer::<SyncImportKeys, _>(|| service.sync_import_keys(params))
            }
            Self::Status(params) => answer::<SyncStatus, _>(|| service.sync_status(params)),
            Self::Revert(params) => answer::<SyncRevert, _>(|| service.sync_revert(params)),
            Self::Discard(params) => answer::<SyncDiscard, _>(|| service.sync_discard(params)),
        }
    }
}
