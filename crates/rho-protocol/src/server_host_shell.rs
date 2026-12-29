//! The `rho/host/shell/*` host calls ([`crate::methods::HOST_SHELL_OPEN`]
//! and the rest): the [`ShellService`] that answers them, and decoding and
//! running them for [`crate::server_host::HostCall`], behind one of its
//! variants.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported},
    server_host::Caller,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/host/shell/*`, which
/// [`crate::HostService::shell`] hands out: a terminal's shell on the
/// daemon's machine. Each method answers [`ErrorCode::MethodNotFound`]
/// unless overridden. They are host calls: see [`crate::HostService`].
///
/// [`Self::open`] starts the shell and opens its output stream with
/// [`Caller::open_stream_paced`] and [`crate::StreamPacing::Interactive`],
/// whose id names the shell. Stream ids repeat across connections, so the
/// implementor keys its shells by the caller's connection and the id. It
/// writes what the shell prints there from a task
/// of its own, ending it with [`crate::HostStreamWriter::exited`] or
/// [`crate::HostStreamWriter::signaled`]. Once the stream closes
/// ([`crate::HostStreamWriter::closed`]), because the client closed it or
/// left, the implementor hangs up unless the client asked to keep the shell.
///
/// The connection answers [`Self::input`], [`Self::resize`] and
/// [`Self::foreground`] in place,
/// one after another as it read them and before it reads on, so they
/// reach the shell in order, and only for a `shell` that is one of the
/// caller's connection's open streams: another gets
/// [`ErrorCode::InvalidParams`] before the service hears it. They must
/// return without waiting: queue the bytes or size for the shell's own
/// task, or look the foreground up, and answer.
pub trait ShellService: Send + Sync {
    /// Answers `rho/host/shell/open`.
    fn open(
        &self,
        caller: Caller,
        params: HostShellOpenParams,
    ) -> impl Future<Output = Result<HostShellOpenResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_SHELL_OPEN)
    }

    /// Answers `rho/host/shell/attach` for a paired frontend.
    fn attach(
        &self,
        caller: Caller,
        params: HostShellAttachParams,
    ) -> impl Future<Output = Result<HostShellAttachResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_SHELL_ATTACH)
    }

    /// Answers `rho/host/shell/end` for a paired frontend.
    fn end(
        &self,
        caller: Caller,
        params: HostShellEndParams,
    ) -> impl Future<Output = Result<HostShellEndResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_SHELL_END)
    }

    /// Answers `rho/host/shell/list` for a paired frontend.
    fn list(
        &self,
        caller: Caller,
        params: HostShellListParams,
    ) -> impl Future<Output = Result<HostShellListResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(HOST_SHELL_LIST)
    }

    /// Answers `rho/host/shell/input`, in place.
    fn input(
        &self,
        caller: &Caller,
        params: HostShellInputParams,
    ) -> Result<HostShellInputResponse, RpcError> {
        let _ = (caller, params);
        unsupported(HOST_SHELL_INPUT).into_inner()
    }

    /// Answers `rho/host/shell/resize`, in place.
    fn resize(
        &self,
        caller: &Caller,
        params: HostShellResizeParams,
    ) -> Result<HostShellResizeResponse, RpcError> {
        let _ = (caller, params);
        unsupported(HOST_SHELL_RESIZE).into_inner()
    }

    /// Answers `rho/host/shell/foreground`, in place: it may look the
    /// program up, as in the machine's process table, but not wait.
    fn foreground(
        &self,
        caller: &Caller,
        params: HostShellForegroundParams,
    ) -> Result<HostShellForegroundResponse, RpcError> {
        let _ = (caller, params);
        unsupported(HOST_SHELL_FOREGROUND).into_inner()
    }
}

/// An `rho/host/shell/*` call whose params decoded.
pub(crate) enum ShellCall {
    Open(HostShellOpenParams),
    Attach(HostShellAttachParams),
    End(HostShellEndParams),
    List(HostShellListParams),
    Input(HostShellInputParams),
    Resize(HostShellResizeParams),
    Foreground(HostShellForegroundParams),
}

impl ShellCall {
    /// Every method named under it is a shell call.
    pub(crate) const PREFIX: &str = "rho/host/shell/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            HOST_SHELL_OPEN => decode_params::<HostShellOpen>(params).map(Self::Open),
            HOST_SHELL_ATTACH => decode_params::<HostShellAttach>(params).map(Self::Attach),
            HOST_SHELL_END => decode_params::<HostShellEnd>(params).map(Self::End),
            HOST_SHELL_LIST => decode_params::<HostShellList>(params).map(Self::List),
            HOST_SHELL_INPUT => decode_params::<HostShellInput>(params).map(Self::Input),
            HOST_SHELL_RESIZE => decode_params::<HostShellResize>(params).map(Self::Resize),
            HOST_SHELL_FOREGROUND => {
                decode_params::<HostShellForeground>(params).map(Self::Foreground)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Whether the connection answers it in place ([`ShellService`]).
    pub(crate) fn in_place(&self) -> bool {
        match self {
            Self::Input(_) | Self::Resize(_) | Self::Foreground(_) => true,
            Self::Open(_) | Self::List(_) | Self::Attach(_) | Self::End(_) => false,
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run(
        self,
        shell: &impl ShellService,
        caller: Caller,
    ) -> Result<Value, RpcError> {
        match self {
            Self::Open(params) => {
                let call = caller.clone();
                call.answer::<HostShellOpen>(shell.open(caller, params).await)
            }
            Self::Attach(params) => {
                let call = caller.clone();
                call.answer::<HostShellAttach>(shell.attach(caller, params).await)
            }
            Self::End(params) => {
                let call = caller.clone();
                call.answer::<HostShellEnd>(shell.end(caller, params).await)
            }
            Self::List(params) => {
                let call = caller.clone();
                call.answer::<HostShellList>(shell.list(caller, params).await)
            }
            Self::Input(params) => {
                caller.own_stream(&params.shell)?;
                caller.answer::<HostShellInput>(shell.input(&caller, params))
            }
            Self::Resize(params) => {
                caller.own_stream(&params.shell)?;
                caller.answer::<HostShellResize>(shell.resize(&caller, params))
            }
            Self::Foreground(params) => {
                caller.own_stream(&params.shell)?;
                caller.answer::<HostShellForeground>(shell.foreground(&caller, params))
            }
        }
    }
}
