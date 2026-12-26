//! The protocol between the Rho daemon and its frontends.
//!
//! Frontends (the Rho TUI, rho-ui, the `rho acp` adapter, MCP) talk to the
//! per-user Rho daemon over newline-delimited JSON-RPC 2.0. This crate owns
//! that wire contract and has no dependency on `rho-sdk`, so SDK majors never
//! break a frontend build.
//!
//! # Connection lifecycle
//!
//! 1. The client sends [`methods::HELLO`] with its [`PROTOCOL_VERSION`].
//!    Any other request first gets [`ErrorCode::HandshakeRequired`].
//! 2. The daemon accepts a compatible version
//!    ([`ProtocolVersion::is_compatible_with`]), or replies
//!    [`ErrorCode::VersionMismatch`] with a [`VersionMismatch`] saying which
//!    side to change and, for a client newer than the daemon, what
//!    restarting the daemon would cost ([`RestartCost`]). It accepts a
//!    client of another build ([`BuildId`]) that speaks its version, and
//!    answers with a [`BuildSkew`] that says requests may fail and what a
//!    restart would cost.
//! 3. The client sends requests such as [`methods::DAEMON_STATUS`]. The
//!    daemon serves them concurrently and answers each one when it completes,
//!    so responses can arrive out of order; each carries its request's id.
//!    Requests also run concurrently: send one that depends on another only
//!    after that one's response arrives.
//! 4. When the client stops sending or the daemon shuts down, the daemon
//!    answers every request it has already read, then closes the connection.
//!
//! # Events
//!
//! A client follows a session by attaching to it ([`methods::SESSION_ATTACH`]).
//! The daemon then sends the session's events as
//! [`methods::SESSION_EVENT`] notifications, each numbered with its
//! [`Seq`] in the session's [`StreamId`]. A client that reattaches with its
//! [`Cursor`] resumes after the last event it saw, or is reset to the
//! session's saved transcript when the daemon no longer buffers that point
//! (#1657). A client that only reads a session observes it instead
//! ([`methods::SESSION_OBSERVE`]), which follows a loaded session the same
//! way but never loads one. A tool call's events carry the card Rho's TUI draws for it, in
//! the types of [`display`].
//!
//! A client signs the daemon in with a provider's interactive login through
//! [`methods::AUTH_LOGIN`]: the login runs in the daemon, which relays its
//! prompt and end to that client as notifications on the connection that
//! started it, and cancels it when that connection closes (#1662).
//!
//! [`Client`] implements the frontend side, with daemon notifications on its
//! [`Notifications`]; [`serve_connection`] implements the daemon side around a
//! [`Service`], which publishes events through [`subscription()`]. A client
//! that reads each session event's time and a card's typed notification
//! opts in with [`Notifications::with_session_event_envelopes`], and then
//! receives [`DaemonNotification::SessionEventEnvelope`] instead of
//! [`DaemonNotification::SessionEvent`].
//!
//! # Finding the daemon
//!
//! Each rho home has one daemon, listening where [`DaemonEndpoint::locate`]
//! says. [`LocalDaemon`] connects a frontend to it, and starts it with
//! `rho daemon start` when none runs, as the `rho` CLI does.
//!
//! A browser can reach neither a socket nor a program, so on wasm the crate
//! has no `LocalDaemon` or `DaemonEndpoint`. A frontend there brings its own
//! stream, such as a WebSocket that a native server relays to the daemon,
//! and runs the client's I/O on its own executor
//! ([`Client::handshake_with_io`]). It decodes a compressed stream with
//! zstd's C library, so that build needs a clang with the wasm32 target.
//!
//! # Methods
//!
//! [`methods`] lists every method with its params and result types. A
//! session's turn runs in the daemon and outlives the connection that
//! started it; a client that reconnects follows it through
//! [`methods::JOB_LIST`].
//!
//! # Versioning
//!
//! [`PROTOCOL_VERSION`] is independent of this crate's version. Within a
//! major, 0 included, the protocol only adds to what the last rho release
//! shipped: optional fields, methods, notifications, error codes, and values
//! of enums that read unknown values as `Unknown`; receivers ignore fields
//! they do not know. While the major is 0, a client and daemon work together
//! only when both numbers match, so an addition does not raise the minor.
//! From major 1 on it does, and they work together when their majors match.
//! Where these docs say what a protocol minor may add, a rho release may add
//! it at major 0 too, and a daemon of an earlier minor is there one of an
//! earlier release. [`schema::document`] is the protocol as JSON Schema,
//! committed as `schema/protocol.json` in the layout
//! [`schema::document_text`] prints, and CI compares each change with the
//! last release's.

mod browser_relay;
mod build_id;
mod client;
mod client_refused;
mod compression_switch;
mod declared;
pub mod display;
#[cfg(not(target_family = "wasm"))]
mod endpoint;
mod error;
pub mod forge_adapter;
mod forward;
mod frame_stream;
mod host_streams;
mod jsonrpc;
#[cfg(not(target_family = "wasm"))]
mod local_daemon;
#[cfg(windows)]
mod local_daemon_pipe;
mod login_relay;
pub mod methods;
mod pairing;
mod pairing_redeem;
mod push_payload;
mod root_method_names;
mod root_methods;
pub mod schema;
mod server;
mod server_answers;
mod server_backlog;
mod server_bot;
mod server_browser;
mod server_calls;
mod server_codec;
mod server_compression;
mod server_connection;
mod server_control;
mod server_device;
mod server_effect;
mod server_export;
mod server_global_files;
mod server_host;
mod server_host_forge;
mod server_host_fs;
mod server_host_git;
mod server_host_shell;
mod server_in_flight;
mod server_linked;
mod server_mcp_status;
mod server_mesh;
mod server_outbox;
mod server_queue;
mod server_read;
mod server_route;
mod server_schedule;
mod server_session_order;
mod server_settings;
mod server_skills;
mod server_streams;
mod server_sync;
mod server_triggers;
mod server_upload;
mod server_worktrees;
mod subscription;
mod transport;
mod version;
mod zstd_codec;
// Only a daemon encodes: leaving the encoder out keeps a browser client
// about 38 KB gzipped over one without zstd, where both cost 119 KB.
#[cfg(not(target_family = "wasm"))]
mod zstd_encoder;

pub use browser_relay::{browser_frames, BrowserFrameSender, BrowserFrames, FrameRefused};
pub use build_id::BuildId;
#[cfg(not(target_family = "wasm"))]
pub use client::upload::{UploadError, UploadProgress, UploadSource};
pub use client::{
    Client, ClientError, DaemonNotification, HandshakeOptions, Handshaken, Notifications,
    RefusedClient,
};
pub use compression_switch::COMPRESSION_ENV;
#[cfg(not(target_family = "wasm"))]
pub use endpoint::{DaemonEndpoint, SocketPathTooLong};
pub use error::ErrorCode;
pub use forward::{BuiltJobs, ConfigWatch, JobWatch, ModelWatch};
pub use frame_stream::{frame_channel, FrameReceiver, FrameSender, FrameStream, FrameStreamClosed};
pub use host_streams::{HostStreamClosed, HostStreamWriter, StreamPacing, TryWriteError};
pub use jsonrpc::{
    FrameError, Message, MessageReader, MessageWriter, Notification, ParseError, Request,
    RequestId, Response, RpcError, MAX_LINE_BYTES,
};
#[cfg(not(target_family = "wasm"))]
pub use local_daemon::{LocalDaemon, LocalDaemonError};
pub use login_relay::{login_relay, LoginRelay, LoginStream};
pub use methods::{
    GuestAccess, GuestCreateParams, GuestCreateResponse, GuestGrant, GuestInstallParams,
    GuestInstallResponse, GuestRevokeParams, GuestRevokeResponse, GuestStatusParams,
    GuestStatusResponse,
};
pub use pairing::{
    AnyPairing, BridgeToken, BridgeTokenError, BridgeUrl, BridgeUrlError, CodePairing, Pairing,
    PairingCode, PairingCodeError, PairingError, PairingIntent,
};
pub use pairing_redeem::{PairRequest, PairResponse};
pub use push_payload::{
    check_push_key, check_push_token, AskFingerprint, PushContent, PushKeyError, PushTokenError,
    SealedPush, SurfacePushContent, PUSH_CONTENT_MAX_BYTES, PUSH_CONTENT_VERSION, PUSH_INFO,
    SURFACE_PUSH_CONTENT_VERSION,
};
#[cfg(feature = "push-seal")]
pub use push_payload::{
    open_push, open_surface_push, seal_push, seal_surface_push, PushOpenError, PushSealError,
};
pub use root_method_names::*;
pub use root_methods::*;
pub use server::Service;
pub use server_bot::{BotService, BotWatch};
pub use server_compression::{CompressionDeclined, CompressionHooks, MAX_COMPRESSED_CONNECTIONS};
pub use server_connection::ConnectionId;
pub use server_connection::{serve_connection, CLOSE_GRACE};
pub use server_control::ControlService;
pub use server_device::DeviceService;
pub use server_export::{TranscriptPart, TranscriptStream};
pub use server_host::{Caller, HostService};
pub use server_host_forge::ForgeService;
pub use server_host_fs::FsService;
pub use server_host_git::GitService;
pub use server_host_shell::ShellService;
pub use server_in_flight::SlowClose;
pub use server_linked::LinkedService;
pub use server_mcp_status::McpStatusService;
pub use server_mesh::MeshService;
pub use server_queue::QueueService;
pub use server_session_order::{InTurnCall, SessionOrder};
pub use server_settings::SettingsService;
pub use server_triggers::{TriggerService, TriggerWatch};
pub use server_upload::UploadService;
pub use server_worktrees::WorktreeService;
pub use subscription::{
    subscription, subscription_of, Published, Publisher, StreamEvent, Subscription,
};
pub use transport::CloseOnShutdown;
pub use version::{
    BuildSkew, ProtocolVersion, RefusedConnection, RestartCost, VersionFix, VersionMismatch,
    VersionRefusal, PROTOCOL_VERSION,
};
