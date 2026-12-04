//! A person's frontend using the forge CLI on the daemon's machine, `gh`:
//! whether it is there and signed in ([`FORGE_STATUS`]), acting on a pull
//! request through it ([`FORGE_PULL_REQUEST_ACT`]), and fetching a forge's
//! pictures with its token ([`FORGE_FETCH`]), as rho-ui's scripts did over
//! ssh. A daemon that serves them names [`super::DaemonFeature::HostForge`].
//!
//! They are host calls ([`super::host`]): each needs
//! [`super::ClientCapability::Answer`] and runs `gh` with the login
//! environment of [`super::HOST_INFO`], never prompting, and runs the
//! program a call names as `gh`, which a client takes from
//! [`FORGE_STATUS`]. Each call has [`FORGE_DEADLINE_SECS`] in all. The
//! daemon logs each with the pull request it names, or the scheme, host and
//! path of the URL, never a URL's query, a comment's text or a token.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{HostPath, HostStreamId, PullRequestId, PullRequestMergeMethod};

/// Find `gh`, and say whether it runs and which accounts it is signed in to.
pub const FORGE_STATUS: &str = "rho/forge/status";
/// Act on a pull request through `gh`: comment, mark ready or draft, merge.
pub const FORGE_PULL_REQUEST_ACT: &str = "rho/forge/pull_request/act";
/// Fetch a picture from a forge or its image hosts, signed in where it is
/// the forge's own.
pub const FORGE_FETCH: &str = "rho/forge/fetch";

/// The most bytes [`FORGE_FETCH`] reads, whatever a request asks.
//
// GitHub's own limit on an image attached to an issue or pull request is
// 10 MB (GitHub Docs, "Attaching files"); those in rho's and rho-ui's 200
// newest pull requests were 216 bytes to 445 kB, while a video, which
// `user-attachments` also serves, was 87 MB.
pub const FORGE_FETCH_MAX_BYTES: u64 = 10 << 20;

/// The most redirects [`FORGE_FETCH`] follows, each checked as the URL is.
//
// `user-attachments` and a repository's `assets` redirected once, to
// storage, and `user-images` and `avatars` not at all (rho-ui
// `forge/picture.rs` `MAX_REDIRECTS`).
pub const FORGE_FETCH_MAX_REDIRECTS: u32 = 3;

/// The most seconds a forge call takes, `gh` or the fetch with all its
/// redirects; past it the call gets [`crate::ErrorCode::HostCallFailed`]
/// saying so.
//
// rho-ui's `forge::DEADLINE`: 25 pull requests' full details answered in
// 4.9 s on 2026-11-22, and 10 MiB of picture comes within it on a link of
// 210 kB/s or more.
pub const FORGE_DEADLINE_SECS: u64 = 60;

/// Params of [`FORGE_STATUS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeStatusParams {
    /// The program a person set for `gh`, as they wrote it: an absolute
    /// path, one from the home (`~/…`), or a name to find on the `PATH`.
    /// Absent: find `gh` on the `PATH`, then through the login shell, then
    /// among mise's shims. An empty one is as if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh: Option<String>,
}

impl ForgeStatusParams {
    pub fn new(gh: Option<String>) -> Self {
        Self { gh }
    }
}

/// Result of [`FORGE_STATUS`]. Protocol minors may add outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GhStatus {
    /// No `gh` was found; a program a person set is never missing.
    Missing,
    /// A `gh`, which may or may not run.
    Found {
        found_by: GhFoundBy,
        /// The program, which the other forge calls take as their `gh`.
        path: HostPath,
        state: GhState,
    },
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// How [`GhStatus::Found`] found `gh`. Protocol minors may add ways.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GhFoundBy {
    /// As the person set it.
    Setting,
    Path,
    /// Through the login shell, as a terminal would.
    LoginShell,
    /// Among mise's shims.
    Mise,
    /// A way a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a found `gh` runs. Protocol minors may add states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GhState {
    /// It does not run, or is too old to list its accounts: `why` says so,
    /// for people.
    Broken { why: String },
    /// It runs.
    Ready {
        /// As `gh --version` gives it, such as `2.99.0`.
        version: String,
        /// The accounts it is signed in to, by host.
        accounts: Vec<GhAccount>,
    },
    /// A state a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One account `gh` is signed in to, as `gh auth status` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct GhAccount {
    /// The forge's host, such as `github.com`.
    pub host: String,
    /// The account's login; empty when the forge refused its token.
    pub login: String,
    /// Whether it is the one `gh` uses for its host.
    pub active: bool,
    pub auth: GhAuth,
    /// `https` or `ssh`, as `gh` clones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_source: Option<GhTokenSource>,
    /// The token's scopes, as `gh` lists them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<String>,
}

impl GhAccount {
    /// An account of `login` on `host`, `active` or not, signed in as
    /// `auth`; the rest absent.
    pub fn new(
        host: impl Into<String>,
        login: impl Into<String>,
        active: bool,
        auth: GhAuth,
    ) -> Self {
        Self {
            host: host.into(),
            login: login.into(),
            active,
            auth,
            git_protocol: None,
            token_source: None,
            scopes: None,
        }
    }

    /// The same account, cloning over `git_protocol`, its token from
    /// `token_source`, with `scopes`.
    pub fn with_details(
        mut self,
        git_protocol: Option<String>,
        token_source: Option<GhTokenSource>,
        scopes: Option<String>,
    ) -> Self {
        self.git_protocol = git_protocol;
        self.token_source = token_source;
        self.scopes = scopes;
        self
    }
}

/// Whether an account's token works. Protocol minors may add states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GhAuth {
    SignedIn,
    /// The forge refused the token; `why` says so, for people.
    Refused {
        why: String,
    },
    /// `gh` could not ask the forge: `why`, for people. Acting may still
    /// work, and says if it does not.
    Unreachable {
        why: String,
    },
    /// A state a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where `gh` keeps an account's token. Protocol minors may add sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GhTokenSource {
    /// The system keyring.
    Keyring,
    /// An environment variable, by `name`, such as `GH_TOKEN`.
    Variable { name: String },
    /// A file, such as `gh`'s own `hosts.yml`.
    File { path: HostPath },
    /// A source a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`FORGE_PULL_REQUEST_ACT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgePullRequestActParams {
    /// The program the daemon runs as `gh`, as [`FORGE_STATUS`] found it.
    pub gh: HostPath,
    /// The pull request, which `gh` reaches by its repository alone, in no
    /// checkout.
    pub pull_request: PullRequestId,
    pub action: ForgePullRequestAction,
}

impl ForgePullRequestActParams {
    pub fn new(gh: HostPath, pull_request: PullRequestId, action: ForgePullRequestAction) -> Self {
        Self {
            gh,
            pull_request,
            action,
        }
    }
}

/// What to do to a pull request. Protocol minors may add actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForgePullRequestAction {
    /// Comment `body` on it.
    Comment { body: String },
    /// Mark it ready for review.
    Ready,
    /// Turn it back into a draft.
    Draft,
    /// Merge it by `method`, only if its head is still the commit
    /// `head_oid` (its whole id, as [`super::PullRequestSummary::head_oid`]
    /// gives it), so a push the person has not seen is never merged. Its
    /// branch stays. A `method` the daemon does not know gets
    /// [`crate::ErrorCode::InvalidParams`].
    Merge {
        method: PullRequestMergeMethod,
        head_oid: String,
    },
    /// An action a newer client names that this daemon does not know; it
    /// answers [`crate::ErrorCode::InvalidParams`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Result of [`FORGE_PULL_REQUEST_ACT`]: `gh` did it. When `gh` fails, the
/// call gets [`crate::ErrorCode::HostCallFailed`] with `gh`'s own words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgePullRequestActResponse {}

/// Params of [`FORGE_FETCH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeFetchParams {
    /// An `https` URL whose host, with no user or port, is the forge
    /// `host`, one of its subdomains, one of `githubusercontent.com`'s, or
    /// `github-production-user-asset-6210df.s3.amazonaws.com`, where
    /// GitHub keeps attachments; anything else is refused.
    pub url: String,
    /// The forge the picture is for, such as `github.com`: which hosts may
    /// be fetched from, and the one `gh`'s token goes to.
    pub host: String,
    /// The `gh` signed in to `host`, as [`FORGE_STATUS`] found it, whose
    /// token signs a fetch from `host` exactly, its case aside, and from no
    /// other host, a subdomain of it included: a picture's URL comes from
    /// text anyone may write. Absent, or when `gh` gives no token within
    /// 10 seconds: fetch unsigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh: Option<HostPath>,
    /// The most bytes to fetch, up to [`FORGE_FETCH_MAX_BYTES`] whatever
    /// this asks ([`Self::byte_limit`]).
    pub max_bytes: u64,
}

impl ForgeFetchParams {
    pub fn new(
        url: impl Into<String>,
        host: impl Into<String>,
        gh: Option<HostPath>,
        max_bytes: u64,
    ) -> Self {
        Self {
            url: url.into(),
            host: host.into(),
            gh,
            max_bytes,
        }
    }

    /// The most bytes the fetch reads: `max_bytes`, up to
    /// [`FORGE_FETCH_MAX_BYTES`].
    pub fn byte_limit(&self) -> u64 {
        self.max_bytes.min(FORGE_FETCH_MAX_BYTES)
    }
}

/// Result of [`FORGE_FETCH`]: the forge answered with the picture, after at
/// most [`FORGE_FETCH_MAX_REDIRECTS`] redirects, each checked as the URL is.
/// A fetch that will not work on asking again, as from a host not allowed,
/// past the redirects, or of a picture that says it is longer than the
/// limit, gets [`crate::ErrorCode::ForgeFetchRefused`]; one that failed this
/// time, as on a network error or a status other than success, gets
/// [`crate::ErrorCode::HostCallFailed`]. Protocol minors may add fields,
/// none of which carries a stream a client did not ask for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeFetchResponse {
    /// The picture's bytes. One longer than the limit that did not say so
    /// up front ends [`super::HostStreamEnd::Truncated`] there, which a
    /// client takes as refused, as it would
    /// [`crate::ErrorCode::ForgeFetchRefused`].
    pub stream: HostStreamId,
}

impl ForgeFetchResponse {
    pub fn new(stream: HostStreamId) -> Self {
        Self { stream }
    }
}
