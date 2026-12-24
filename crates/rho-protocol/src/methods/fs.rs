//! A person's frontend reading and making folders and files on the daemon's
//! machine ([`FS_LOOK`], [`FS_FILES`], [`FS_READ`], [`FS_IS_FILE`],
//! [`FS_MAKE_FOLDER`], [`FS_REMOVE_EMPTY_FOLDER`]), as rho-ui's scripts did
//! over ssh, and saving a text file there ([`FS_WRITE`]). A daemon that
//! serves them names [`super::DaemonFeature::HostFs`], and
//! [`super::DaemonFeature::HostFsWrite`] for [`FS_WRITE`].
//!
//! They are host calls ([`super::host`]): each needs
//! [`super::ClientCapability::Answer`], works with the daemon's own
//! permissions and the machine's [`HostPath`] spelling, and the daemon logs
//! it with the paths it names, never what a file holds. A path whose name
//! is not UTF-8 cannot travel in a [`HostPath`], so the calls leave such
//! paths out of what they answer, streamed paths included.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{is_zero, GitHead, HostPath, HostStreamId};

/// Resolve a folder to its real path and project, list a folder's
/// subfolders, or both. Neither part failing fails the call: each answers
/// what it found.
pub const FS_LOOK: &str = "rho/fs/look";
/// Stream the paths of the files in a folder, as git sees them in a
/// repository.
pub const FS_FILES: &str = "rho/fs/files";
/// Read one file, up to a limit.
pub const FS_READ: &str = "rho/fs/read";
/// Save a file's whole text, if what is there is what the client says.
pub const FS_WRITE: &str = "rho/fs/write";
/// Which of some paths are files.
pub const FS_IS_FILE: &str = "rho/fs/is_file";
/// Make a folder, with a free name.
pub const FS_MAKE_FOLDER: &str = "rho/fs/make_folder";
/// Remove a folder if it is empty.
pub const FS_REMOVE_EMPTY_FOLDER: &str = "rho/fs/remove_empty_folder";

/// Params of [`FS_LOOK`]: what to look at. Either may be absent; the answer
/// has a part for each one asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsLookParams {
    /// A folder to resolve: its real path and its project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve: Option<HostPath>,
    /// A folder whose subfolders to list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<HostPath>,
}

impl FsLookParams {
    /// Resolve `resolve` and list `list`, each if given.
    pub fn new(resolve: Option<HostPath>, list: Option<HostPath>) -> Self {
        Self { resolve, list }
    }
}

/// Result of [`FS_LOOK`]. Protocol minors may add fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsLookResponse {
    /// What the folder to resolve is; present when one was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<FsResolved>,
    /// What the folder to list holds; present when one was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing: Option<FsListing>,
}

impl FsLookResponse {
    pub fn new(resolved: Option<FsResolved>, listing: Option<FsListing>) -> Self {
        Self { resolved, listing }
    }
}

/// What a folder to resolve is. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsResolved {
    /// A folder, through any symlinks.
    Folder {
        /// The folder with its symlinks resolved.
        real: HostPath,
        /// The project it belongs to: the main checkout of the git
        /// repository it is in, a linked worktree's included, or the
        /// worktree itself for a bare repository's; `real` outside a
        /// repository.
        project: HostPath,
    },
    /// Nothing there, something other than a folder, or a folder the
    /// daemon cannot enter.
    NotFolder,
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What a folder to list holds. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsListing {
    /// Its subfolders, in no particular order: the client sorts them.
    Listed {
        /// The folder with its symlinks resolved; absent when it cannot be
        /// entered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        real: Option<HostPath>,
        subfolders: Vec<FsSubfolder>,
    },
    /// Nothing is there, a broken symlink included.
    Gone,
    /// Something other than a folder is there.
    NotFolder,
    /// The daemon may not read it.
    Denied,
    /// Reading it failed otherwise, for the reason `message` gives people.
    Failed { message: String },
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One subfolder of a listed folder, through any symlink: hidden ones too,
/// which a client may leave out. One whose name is not UTF-8 is left out,
/// since a host call cannot name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsSubfolder {
    /// Its name, not its path.
    pub name: String,
    /// Present when it is the top of a git checkout: it holds a `.git`
    /// folder, or a `.git` file naming one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<FsGitCheckout>,
}

impl FsSubfolder {
    pub fn new(name: impl Into<String>, git: Option<FsGitCheckout>) -> Self {
        Self {
            name: name.into(),
            git,
        }
    }
}

/// A subfolder that is the top of a git checkout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsGitCheckout {
    /// What its `HEAD` file names; absent when it cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<GitHead>,
}

impl FsGitCheckout {
    pub fn new(head: Option<GitHead>) -> Self {
        Self { head }
    }
}

/// Params of [`FS_FILES`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsFilesParams {
    /// The folder whose files to list.
    pub folder: HostPath,
    /// The most bytes of paths to stream, their NUL endings included; the
    /// stream ends [`super::HostStreamEnd::Truncated`] before the path that
    /// would pass it.
    pub limit: u64,
}

impl FsFilesParams {
    pub fn new(folder: HostPath, limit: u64) -> Self {
        Self { folder, limit }
    }
}

/// Result of [`FS_FILES`]. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsFilesResponse {
    /// The paths, each ended by a NUL byte: relative to the folder, parts
    /// joined by `/` on every machine, under the folder only, UTF-8, one
    /// that is not left out. In a git
    /// work tree, the files git tracks that are there and those it does
    /// not ignore; elsewhere every file, a symlink as one, depth first.
    pub stream: HostStreamId,
}

impl FsFilesResponse {
    pub fn new(stream: HostStreamId) -> Self {
        Self { stream }
    }
}

/// The most bytes [`FS_READ`] answers in the answer itself, whatever
/// [`FsReadParams::inline_bytes`] asks.
//
// What a stream holds unread for one read (1 MiB, host_streams.rs), which
// covers the 400 KB the slowest links rho-ui measured hold in flight, so an
// inline answer holds the daemon to no more than a stream would. rho-ui's
// largest inline read, a session's brief, is 64 KiB.
pub const FS_READ_INLINE_MAX_BYTES: u32 = 1 << 20;

/// Params of [`FS_READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsReadParams {
    /// The folder `path` is in, which must be a folder.
    pub folder: HostPath,
    /// The file: relative to `folder`, or absolute.
    pub path: HostPath,
    /// The most bytes to read; a longer file's read is marked `truncated`
    /// ([`FsReadContent::Inline`]) or its stream ends
    /// [`super::HostStreamEnd::Truncated`].
    pub limit: u64,
    /// The most bytes the answer may carry itself, sparing the client a
    /// stream read's round trip for a small file; a file with more streams.
    /// No more than [`FS_READ_INLINE_MAX_BYTES`] whatever this asks
    /// ([`Self::inline_limit`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub inline_bytes: u32,
}

impl FsReadParams {
    /// Read at most `limit` bytes of `path` in `folder`, carried in the
    /// answer when at most `inline_bytes`.
    pub fn new(folder: HostPath, path: HostPath, limit: u64, inline_bytes: u32) -> Self {
        Self {
            folder,
            path,
            limit,
            inline_bytes,
        }
    }

    /// The most bytes the answer carries: `inline_bytes`, up to
    /// [`FS_READ_INLINE_MAX_BYTES`].
    pub fn inline_limit(&self) -> u32 {
        self.inline_bytes.min(FS_READ_INLINE_MAX_BYTES)
    }
}

/// Result of [`FS_READ`]. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsRead {
    /// A file, through any symlink.
    File {
        /// Its size when opened, which may differ from what reads, as for
        /// a file that grows or one the system makes up as it is read.
        size: u64,
        /// When it last changed, in nanoseconds since the Unix epoch, where
        /// the machine says. With `size`, a stamp a client compares to skip
        /// reading a file it holds again; past 2^53, so a client that reads
        /// JSON numbers as doubles compares it rounded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified_ns: Option<u64>,
        content: FsReadContent,
    },
    /// Nothing is there, or something other than a file, such as a folder
    /// or a pipe.
    Gone,
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What a file read holds. Protocol minors may add kinds, none of which
/// carries a stream a client did not ask for: one that reads it as
/// `Unknown` could not close it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsReadContent {
    /// What was read, up to the read's `limit`, in the answer.
    Inline {
        /// The bytes, base64-encoded.
        data: String,
        /// The file has more than the read's `limit`, which `data` holds.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
    },
    /// More than the answer may carry: read it from this stream.
    Stream { stream: HostStreamId },
    /// A kind a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`FS_WRITE`]. A request is one message, so with its JSON
/// escapes the text is at most [`crate::MAX_LINE_BYTES`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsWriteParams {
    /// The folder `path` is in, which must be a folder.
    pub folder: HostPath,
    /// The file: relative to `folder`, or absolute. A link is written
    /// through to the file it leads to, and stays a link.
    pub path: HostPath,
    /// The file's whole new text, written as these UTF-8 bytes, nothing
    /// added or changed.
    pub text: String,
    /// What the client believes is there now; the daemon writes only over
    /// that.
    pub over: FsWriteOver,
}

impl FsWriteParams {
    /// Write `text` to `path` in `folder`, over what `over` says is there.
    pub fn new(
        folder: HostPath,
        path: HostPath,
        text: impl Into<String>,
        over: FsWriteOver,
    ) -> Self {
        Self {
            folder,
            path,
            text: text.into(),
            over,
        }
    }
}

/// What a client that writes a file believes is there now. Protocol minors
/// may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsWriteOver {
    /// The file the client read.
    File {
        /// The SHA-256 of the bytes it read, all of them, in lowercase hex.
        sha256: String,
    },
    /// No file: make it, with the folders missing between `folder` and it,
    /// never `folder` itself.
    Nothing,
}

/// Result of [`FS_WRITE`]. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FsWrite {
    /// The file holds the text: written now, or found to hold it already,
    /// so a write whose answer was lost can be sent again as it was.
    Written {
        /// With `modified_ns`, the stamp [`FS_READ`] answers for the file
        /// as written ([`FsRead::File`]).
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified_ns: Option<u64>,
    },
    /// Something other than what the client said is there; nothing was
    /// written.
    Changed,
    /// The client said a file is there, and nothing is, or something other
    /// than a file; nothing was written.
    Gone,
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`FS_IS_FILE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsIsFileParams {
    /// Absolute paths to check.
    pub paths: Vec<HostPath>,
}

impl FsIsFileParams {
    pub fn new(paths: Vec<HostPath>) -> Self {
        Self { paths }
    }
}

/// Result of [`FS_IS_FILE`]. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsIsFileResponse {
    /// For each path asked, in order, whether it is a file, through any
    /// symlink.
    pub is_file: Vec<bool>,
}

impl FsIsFileResponse {
    pub fn new(is_file: Vec<bool>) -> Self {
        Self { is_file }
    }
}

/// Params of [`FS_MAKE_FOLDER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsMakeFolderParams {
    /// The folder to make the new one in, made with its parents if it is
    /// not there.
    pub parent: HostPath,
    /// The new folder's name, one path part: the folder made is the first
    /// of `name`, `name-2`, `name-3`, … that nothing holds, taken by making
    /// it, so two clients never get the same one. Absent: make `parent`
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl FsMakeFolderParams {
    pub fn new(parent: HostPath, name: Option<String>) -> Self {
        Self { parent, name }
    }
}

/// Result of [`FS_MAKE_FOLDER`]. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsMakeFolderResponse {
    /// The folder made, or `parent` without a `name`, with its symlinks
    /// resolved.
    pub path: HostPath,
}

impl FsMakeFolderResponse {
    pub fn new(path: HostPath) -> Self {
        Self { path }
    }
}

/// Params of [`FS_REMOVE_EMPTY_FOLDER`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsRemoveEmptyFolderParams {
    /// The folder to remove, which must be empty: one that is not stays,
    /// and the call fails.
    pub path: HostPath,
}

impl FsRemoveEmptyFolderParams {
    pub fn new(path: HostPath) -> Self {
        Self { path }
    }
}

/// Result of [`FS_REMOVE_EMPTY_FOLDER`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct FsRemoveEmptyFolderResponse {}
