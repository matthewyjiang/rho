//! The `rho/fs/*` host calls ([`crate::methods::FS_LOOK`] and the rest):
//! the [`FsService`] that answers them, and decoding and running them
//! for [`crate::server_host::HostCall`], behind one of its variants.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported, Encoded},
    server_host::Caller,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/fs/*`, which [`crate::HostService::fs`]
/// hands out. Each method answers [`crate::ErrorCode::MethodNotFound`]
/// unless overridden. They are host calls: see [`crate::HostService`].
pub trait FsService: Send + Sync {
    /// Answers `rho/fs/look`.
    fn look(
        &self,
        caller: Caller,
        params: FsLookParams,
    ) -> impl Future<Output = Result<FsLookResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_LOOK)
    }

    /// Answers `rho/fs/files`.
    fn files(
        &self,
        caller: Caller,
        params: FsFilesParams,
    ) -> impl Future<Output = Result<FsFilesResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_FILES)
    }

    /// Answers `rho/fs/read`.
    fn read(
        &self,
        caller: Caller,
        params: FsReadParams,
    ) -> impl Future<Output = Result<FsRead, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_READ)
    }

    /// Answers `rho/fs/write`.
    fn write(
        &self,
        caller: Caller,
        params: FsWriteParams,
    ) -> impl Future<Output = Result<FsWrite, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_WRITE)
    }

    /// Answers `rho/fs/is_file`.
    fn is_file(
        &self,
        caller: Caller,
        params: FsIsFileParams,
    ) -> impl Future<Output = Result<FsIsFileResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_IS_FILE)
    }

    /// Answers `rho/fs/make_folder`.
    fn make_folder(
        &self,
        caller: Caller,
        params: FsMakeFolderParams,
    ) -> impl Future<Output = Result<FsMakeFolderResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_MAKE_FOLDER)
    }

    /// Answers `rho/fs/remove_empty_folder`.
    fn remove_empty_folder(
        &self,
        caller: Caller,
        params: FsRemoveEmptyFolderParams,
    ) -> impl Future<Output = Result<FsRemoveEmptyFolderResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FS_REMOVE_EMPTY_FOLDER)
    }
}

/// An `rho/fs/*` call whose params decoded.
pub(crate) enum FsCall {
    Look(FsLookParams),
    Files(FsFilesParams),
    Read(FsReadParams),
    Write(FsWriteParams),
    IsFile(FsIsFileParams),
    MakeFolder(FsMakeFolderParams),
    RemoveEmptyFolder(FsRemoveEmptyFolderParams),
}

impl FsCall {
    /// Every method named under it is an fs call.
    pub(crate) const PREFIX: &str = "rho/fs/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            FS_LOOK => decode_params::<FsLook>(params).map(Self::Look),
            FS_FILES => decode_params::<FsFiles>(params).map(Self::Files),
            FS_READ => decode_params::<FsReadMethod>(params).map(Self::Read),
            FS_WRITE => decode_params::<FsWriteMethod>(params).map(Self::Write),
            FS_IS_FILE => decode_params::<FsIsFile>(params).map(Self::IsFile),
            FS_MAKE_FOLDER => decode_params::<FsMakeFolder>(params).map(Self::MakeFolder),
            FS_REMOVE_EMPTY_FOLDER => {
                decode_params::<FsRemoveEmptyFolder>(params).map(Self::RemoveEmptyFolder)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run(
        self,
        fs: &impl FsService,
        caller: Caller,
    ) -> Result<Encoded, RpcError> {
        let call = caller.clone();
        match self {
            Self::Look(params) => call.answer::<FsLook>(fs.look(caller, params).await),
            Self::Files(params) => call.answer::<FsFiles>(fs.files(caller, params).await),
            Self::Read(params) => call.answer::<FsReadMethod>(fs.read(caller, params).await),
            Self::Write(params) => call.answer::<FsWriteMethod>(fs.write(caller, params).await),
            Self::IsFile(params) => call.answer::<FsIsFile>(fs.is_file(caller, params).await),
            Self::MakeFolder(params) => {
                call.answer::<FsMakeFolder>(fs.make_folder(caller, params).await)
            }
            Self::RemoveEmptyFolder(params) => {
                call.answer::<FsRemoveEmptyFolder>(fs.remove_empty_folder(caller, params).await)
            }
        }
    }
}
