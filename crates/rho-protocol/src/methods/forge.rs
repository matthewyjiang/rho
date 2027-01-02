//! A person's frontend using the source control forges of the daemon's
//! machine: which there are and whether each works ([`FORGE_LIST`]), acting
//! on a pull request through its host's forge ([`FORGE_ACT`]), reading one
//! ([`FORGE_SHOW`]), what it changes ([`FORGE_DIFF`]) and its artifacts ([`FORGE_ARTIFACTS`]), and
//! fetching a forge's pictures ([`FORGE_FETCH`]). A daemon that serves the first two names
//! [`super::DaemonFeature::Forges`], one that serves the third
//! [`super::DaemonFeature::ForgeShow`], and one that serves the fourth
//! [`super::DaemonFeature::ForgeDiff`].
//!
//! [`FORGE_STATUS`] and [`FORGE_PULL_REQUEST_ACT`] are the earlier calls,
//! which know only `gh` and take its path from the client. A daemon that
//! serves them and [`FORGE_FETCH`] names
//! [`super::DaemonFeature::HostForge`].
//!
//! They are host calls ([`super::host`]): each needs
//! [`super::ClientCapability::Answer`] and runs the forge's program with
//! the login environment of [`super::HOST_INFO`], never prompting, but for
//! [`FORGE_SHOW`], which reads as the daemon's own reads do. A call
//! that takes a `gh` runs that program, which a client takes from
//! [`FORGE_LIST`] or [`FORGE_STATUS`]. Each call has
//! [`FORGE_DEADLINE_SECS`] in all. The daemon logs each with the pull
//! request it names, or the scheme, host and path of the URL, never a URL's
//! query, a comment's text, a patch or a token.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    HostPath, HostStreamId, PullRequestActionKind, PullRequestId, PullRequestMergeMethod,
    GIT_DIFF_MAX_BYTES,
};

/// List the forges the daemon's machine reads and acts on pull requests
/// through, each with its host and whether it works.
pub const FORGE_LIST: &str = "rho/forge/list";
/// Act on a pull request through the forge that serves its host: comment,
/// mark ready or draft, merge.
pub const FORGE_ACT: &str = "rho/forge/act";
/// Read what a pull request changes, through the forge that serves its host.
pub const FORGE_DIFF: &str = "rho/forge/diff";
/// List a pull request's artifacts: the reports people and tools attach to
/// it, as in GitHub's Artifacts tab. An earlier daemon answers
/// [`crate::ErrorCode::MethodNotFound`]: a client shows none, as when the
/// forge fails.
pub const FORGE_ARTIFACTS: &str = "rho/forge/artifacts";
/// Read a pull request in full now, linked to a session or not, through the
/// forge that serves its host. It links and watches nothing. When it can't be
/// read, or no forge serves its host, the call gets
/// [`crate::ErrorCode::HostCallFailed`] saying why, for people. One too long
/// for a message gets [`crate::ErrorCode::InternalError`].
pub const FORGE_SHOW: &str = "rho/forge/show";
/// Find `gh`, and say whether it runs and which accounts it is signed in to.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove FORGE_STATUS with its params, GhStatus and GhState; FORGE_LIST answers it for every forge.
///
/// Clients of a daemon without [`super::DaemonFeature::Forges`] still call
/// it, and a method cannot go in a minor.
pub const FORGE_STATUS: &str = "rho/forge/status";
/// Act on a pull request through `gh`: comment, mark ready or draft, merge.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove FORGE_PULL_REQUEST_ACT with its params and response; FORGE_ACT takes no program.
///
/// Clients of a daemon without [`super::DaemonFeature::Forges`] still call
/// it, and neither the method nor its `gh` can go in a minor.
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

/// The most bytes of patch [`FORGE_DIFF`] streams, as many as
/// [`super::GIT_DIFF`]; a request asking for more gets
/// [`crate::ErrorCode::InvalidParams`] naming both.
//
// The daemon holds the patch until its client has read it. Of 14 large pull
// requests on GitHub the largest patch was 3.0 MB, of 1,798 files.
pub const FORGE_DIFF_MAX_BYTES: u64 = GIT_DIFF_MAX_BYTES;

/// The most seconds a forge call takes, `gh` or the fetch with all its
/// redirects; past it the call gets [`crate::ErrorCode::HostCallFailed`]
/// saying so.
//
// rho-ui's `forge::DEADLINE`: 25 pull requests' full details answered in
// 4.9 s on 2026-11-22, and 10 MiB of picture comes within it on a link of
// 210 kB/s or more.
pub const FORGE_DEADLINE_SECS: u64 = 60;

/// Params of [`FORGE_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeListParams {}

/// Result of [`FORGE_LIST`]: a forge that is missing, broken or too slow
/// says so in its own entry and hides no other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeListResponse {
    /// `github.com` first, then the others by host.
    pub forges: Vec<ListedForge>,
}

impl ForgeListResponse {
    pub fn new(forges: Vec<ListedForge>) -> Self {
        Self { forges }
    }
}

/// The forge that serves one host on the daemon's machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ListedForge {
    /// Such as `github.com`, in lowercase: the
    /// [`PullRequestId::host`] of the pull requests it serves.
    pub host: String,
    /// What people call it, such as `GitHub`.
    pub label: String,
    pub kind: ForgeKind,
    pub source: ForgeSource,
    pub state: ForgeState,
    /// The accounts it lists on `host`. Empty when it has none or did not
    /// run, and when its token has no account to name, as `gh`'s from
    /// `GH_ENTERPRISE_TOKEN`: that may still read and act, so none listed
    /// does not say it is signed out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<GhAccount>,
    /// What it can do to a pull request. Empty when it only reads them, or
    /// did not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PullRequestActionKind>,
}

impl ListedForge {
    /// The forge of `host`, with no accounts or actions.
    pub fn new(
        host: impl Into<String>,
        label: impl Into<String>,
        kind: ForgeKind,
        source: ForgeSource,
        state: ForgeState,
    ) -> Self {
        Self {
            host: host.into(),
            label: label.into(),
            kind,
            source,
            state,
            accounts: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// The same forge, signed in to `accounts`.
    pub fn with_accounts(mut self, accounts: Vec<GhAccount>) -> Self {
        self.accounts = accounts;
        self
    }

    /// The same forge, able to do `actions`.
    pub fn with_actions(mut self, actions: Vec<PullRequestActionKind>) -> Self {
        self.actions = actions;
        self
    }
}

/// What a forge runs. Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForgeKind {
    /// GitHub's CLI, which rho knows how to run.
    Gh {
        /// The `gh` found, which [`FORGE_FETCH`] takes to sign a fetch.
        /// Absent when there is none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program: Option<HostPath>,
        /// How it was found. Absent when there is none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        found_by: Option<GhFoundBy>,
    },
    /// A program connecting another forge, built in or configured by the user.
    Adapter {
        /// The program, or its name as the config gives it when it was not
        /// found; never its arguments.
        program: HostPath,
    },
    /// A kind a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Why a host has a forge. Protocol minors may add sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForgeSource {
    /// Rho serves this host without configuration.
    BuiltIn,
    /// Its entry in `[forges]` of `config.toml`
    /// ([`super::ConfigTable::Forges`]).
    Config,
    /// An extension the user turned on connects it.
    Extension,
    /// It has no entry, and `gh` holds a sign-in for it.
    SignedIn,
    /// A source a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Whether a forge's program runs. Protocol minors may add states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForgeState {
    /// It runs. [`ListedForge::accounts`] are those it is signed in to.
    Ready {
        /// The program's version, such as `2.99.0`, when it gives one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    /// Its program was not found.
    Missing,
    /// It does not run, is too old, or did not answer in time: `why` says
    /// so, for people.
    Broken { why: String },
    /// A state a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`FORGE_ACT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeActParams {
    /// The pull request, whose host says which forge acts on it.
    pub pull_request: PullRequestId,
    pub action: ForgePullRequestAction,
    /// For a merge or a pinned custom action of a pull request whose summary
    /// has `repos`, that summary's [`super::PullRequestSummary::seen`]: it is
    /// done only while each of its heads there is still the one the person
    /// saw, and refused without `seen`. Other actions ignore it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): move ForgeActParams::seen into ForgePullRequestAction::Merge and ForgePullRequestAction::Custom, beside the `head_oid` it completes, and mark both variants #[non_exhaustive].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

impl ForgeActParams {
    /// Builds it without `seen` ([`Self::with_seen`]).
    pub fn new(pull_request: PullRequestId, action: ForgePullRequestAction) -> Self {
        Self {
            pull_request,
            action,
            seen: None,
        }
    }

    /// The same, with the `seen` of the summary the person saw, if it has
    /// one.
    #[must_use]
    pub fn with_seen(self, seen: Option<String>) -> Self {
        Self { seen, ..self }
    }
}

/// Result of [`FORGE_ACT`]: the forge did it. When it fails, or no forge
/// serves the pull request's host, the call gets
/// [`crate::ErrorCode::HostCallFailed`] saying why, for people.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeActResponse {}

/// Params of [`FORGE_DIFF`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeDiffParams {
    /// The pull request, whose host says which forge reads it. It may be
    /// merged or closed.
    pub pull_request: PullRequestId,
    /// The most bytes of patch to stream, at most [`FORGE_DIFF_MAX_BYTES`].
    /// Past it the stream holds the leading whole files that fit, and
    /// [`ForgeDiff::Patch::left_out`] names the rest.
    pub limit: u64,
}

impl ForgeDiffParams {
    pub fn new(pull_request: PullRequestId, limit: u64) -> Self {
        Self {
            pull_request,
            limit,
        }
    }
}

/// Result of [`FORGE_DIFF`]. When the forge fails, or none serves the pull
/// request's host, the call gets [`crate::ErrorCode::HostCallFailed`] saying
/// why, for people. Protocol minors may add outcomes, and fields to them,
/// none of which carries a stream a client did not ask for: one that doesn't
/// know it could not close it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForgeDiff {
    /// The patch streams. Each file the pull request changes is in it, or in
    /// `left_out`, or only counted in `files`: `files` less those two are
    /// files nothing names, as past the 3,000 that GitHub lists.
    #[non_exhaustive]
    Patch {
        /// The pull request's head commit it was read at.
        head_oid: String,
        /// How many files the pull request changes. One that turns into a
        /// link, or back, is one file, though git writes it as two patches.
        files: u64,
        /// The files that are not in the patch, in the forge's order.
        left_out: Vec<LeftOutFile>,
        /// The changes since the pull request left its base, in git's patch
        /// format: whole files only, the bytes as the forge gives them. It
        /// ends [`super::HostStreamEnd::Truncated`] when `limit` left out a
        /// file.
        stream: HostStreamId,
    },
    /// The forge's adapter can't read what a pull request changes.
    Unsupported,
    /// An outcome a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl ForgeDiff {
    /// [`Self::Patch`] of a pull request at `head_oid` that changes `files`
    /// files, all but `left_out` and those nothing names in `stream`.
    pub fn patch(
        head_oid: impl Into<String>,
        files: u64,
        left_out: Vec<LeftOutFile>,
        stream: HostStreamId,
    ) -> Self {
        Self::Patch {
            head_oid: head_oid.into(),
            files,
            left_out,
            stream,
        }
    }
}

/// A file a pull request changes that is not in [`ForgeDiff::Patch`]'s
/// stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LeftOutFile {
    /// Its path in the repository, the new one if it was renamed. What is
    /// not UTF-8 in it reads as U+FFFD.
    pub path: String,
    /// How many lines are added in it.
    pub additions: u64,
    /// How many lines are deleted in it.
    pub deletions: u64,
    pub why: LeftOutWhy,
}

impl LeftOutFile {
    pub fn new(path: impl Into<String>, additions: u64, deletions: u64, why: LeftOutWhy) -> Self {
        Self {
            path: path.into(),
            additions,
            deletions,
            why,
        }
    }
}

/// Why a file's changes were left out of a patch. Protocol minors may add
/// reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LeftOutWhy {
    /// The forge gave no text for it, as GitHub for one that is too large, or
    /// didn't say what changed in it, as for a binary file or one that only
    /// moved when the patch is made from GitHub's list of files.
    NoText,
    /// It, or a file before it, did not fit: in [`ForgeDiffParams::limit`],
    /// or in what the forge's adapter may answer.
    Limit,
    /// A reason a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`FORGE_ARTIFACTS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeArtifactsParams {
    /// The pull request, whose host says which forge reads it.
    pub pull_request: PullRequestId,
}

impl ForgeArtifactsParams {
    pub fn new(pull_request: PullRequestId) -> Self {
        Self { pull_request }
    }
}

/// Result of [`FORGE_ARTIFACTS`]. When the forge fails, or none serves the
/// pull request's host, the call gets [`crate::ErrorCode::HostCallFailed`]
/// saying why, for people. Artifacts too long for one message get
/// [`crate::ErrorCode::InternalError`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeArtifactsResponse {
    /// In the forge's order, those of earlier commits among them: at most the
    /// first 100. Empty for a forge that has no artifacts.
    pub artifacts: Vec<PullRequestArtifact>,
}

impl ForgeArtifactsResponse {
    pub fn new(artifacts: Vec<PullRequestArtifact>) -> Self {
        Self { artifacts }
    }
}

/// The newest version of one artifact of a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct PullRequestArtifact {
    /// Two people's artifacts may have the same one.
    pub name: String,
    /// Its page on the forge, which no other artifact has.
    pub url: String,
    /// The commit it was made for. Absent when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_oid: Option<String>,
    /// Its Markdown. Absent for one of another kind, such as an HTML
    /// document, which only its page shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

impl PullRequestArtifact {
    /// One that names no commit and has no Markdown.
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            url: url.into(),
            commit_oid: None,
            body: None,
        }
    }

    /// The same artifact, made for `commit_oid` if it names one.
    #[must_use]
    pub fn with_commit_oid(self, commit_oid: Option<String>) -> Self {
        Self { commit_oid, ..self }
    }

    /// The same artifact, with its Markdown if it has any.
    #[must_use]
    pub fn with_body(self, body: Option<String>) -> Self {
        Self { body, ..self }
    }
}

/// Params of [`FORGE_SHOW`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ForgeShowParams {
    /// The pull request, whose host says which forge reads it.
    pub pull_request: PullRequestId,
}

impl ForgeShowParams {
    pub fn new(pull_request: PullRequestId) -> Self {
        Self { pull_request }
    }
}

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

/// What to do to a pull request. Protocol minors may add actions, each with
/// its [`PullRequestActionKind`].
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
    ///
    /// One of a pull request whose summary has `repos` needs
    /// [`ForgeActParams::seen`] too.
    Merge {
        method: PullRequestMergeMethod,
        head_oid: String,
    },
    /// Do the forge's own action `id`, one of
    /// [`super::PullRequestDetail::custom_actions`], with `head_oid` when
    /// it is `pinned`: then it is done only while the head is still that
    /// commit, as a merge is. An `id` the forge does not offer, or one
    /// sent to `gh`, which offers none, gets
    /// [`crate::ErrorCode::InvalidParams`] or
    /// [`crate::ErrorCode::HostCallFailed`] saying so. A pinned one needs
    /// [`ForgeActParams::seen`] as a merge does.
    Custom {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_oid: Option<String>,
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
    /// be fetched from, and the one `gh`'s token goes to. For Discord
    /// pictures use `discord-avatar`: only `cdn.discordapp.com` is allowed,
    /// without credentials or redirects. Older daemons refuse that pairing.
    pub host: String,
    /// The `gh` signed in to `host`, as [`FORGE_LIST`]
    /// ([`ForgeKind::Gh::program`]) or [`FORGE_STATUS`] found it, whose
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
