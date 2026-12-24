//! The JSON a forge adapter speaks to rho: a program that connects a source
//! control forge, such as Gitea or GitLab, by wrapping its API or its CLI.
//!
//! rho runs one process per call, `<command> <verb>`, writes one request to
//! its stdin and reads one answer from its stdout:
//!
//! | Verb | Request | Answer | Read with |
//! | --- | --- | --- | --- |
//! | `describe` | [`HostRequest`] | [`Description`] | [`read_description`] |
//! | `branch` | [`BranchRequest`] | [`Summary`] or `null` | [`read_branch`] |
//! | `summary` | [`PullRequestRequest`] | [`Summary`] | [`read_summary`] |
//! | `detail` | [`PullRequestRequest`] | [`Detail`] | [`read_detail`] |
//! | `status` | [`HostRequest`] | [`Status`] | [`read_status`] |
//! | `resolve` | [`ResolveRequest`] | [`Resolved`] or `null` | [`read_resolved`] |
//! | `act` | [`ActRequest`] | [`Acted`] | [`read_acted`] |
//!
//! `describe`, `branch` and `summary` are required, and the rest are the
//! ones [`Description`] lists. An adapter that fails exits nonzero with a
//! [`Failure`] ([`read_failure`]).
//!
//! This is a format of its own, versioned by [`PROTOCOL`] and apart from the
//! daemon's [`crate::PROTOCOL_VERSION`]. Unlike the daemon's types, a state
//! or status rho does not know is an error that names its field, since an
//! adapter translates its forge's words into rho's. Only what an adapter
//! offers, and the kind of a [`Failure`], may hold a value from a later rho
//! ([`OrLater`]). Fields rho does not know are ignored, and an optional field
//! may be `null`.
//!
//! What a forge can do that rho's own actions can't say, an adapter offers
//! as a [`CustomAction`], which rho carries to clients without knowing it.
//!
//! [`schema::document`] is the format as JSON Schema, committed as
//! `schema/forge-adapter.json`.

mod answer;
mod custom;
mod detail;
mod link;
mod read;
mod request;
mod scalar;
pub mod schema;

// The watch format reads by the same rules (`crate::watch_adapter`).
pub(crate) use answer::{null_as_default, this_protocol};
pub(crate) use custom::plain_text;
pub(crate) use read::{exited_well, read, read_versioned};
pub(crate) use schema::{bound_u32, of};

pub use answer::{
    Account, Acted, ActionKind, AdapterError, Description, Failure, FailureKind, OptionalVerb,
    PullRequestState, Rollup, Status, Summary,
};
pub use custom::{
    CustomAction, CustomAvailability, CustomGroup, CustomId, InvalidCustomId, InvalidText, Label,
    Note, Scheduled, MERGE_GROUP,
};
pub use detail::{
    Check, CheckStatus, Detail, Mergeable, Post, Review, Thread, ThreadState, Verdict,
};
pub use link::{
    InvalidLinkHost, LinkHost, ResolveRequest, Resolved, PATTERN_MAX_CHARS, REFERENCE_MAX_CHARS,
};
pub use read::{
    read_acted, read_branch, read_description, read_detail, read_failure, read_resolved,
    read_status, read_summary, AnswerError,
};
pub use request::{
    ActRequest, Action, BranchRequest, HostRequest, MergeMethod, PullRequestRequest, Repo,
};
pub use scalar::{
    CommitId, InvalidCommitId, InvalidTimestamp, InvalidWebUrl, OrLater, Timestamp, WebUrl,
};

/// The version of the format, which an adapter names in its
/// [`Description`]. rho refuses an adapter that names another.
pub const PROTOCOL: u32 = 1;
