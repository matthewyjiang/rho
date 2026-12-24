//! The JSON a watch adapter speaks to rho: a program that tells rho what is
//! there in some source, such as open issues, failing CI runs, or the stages
//! of a deployment pipeline. It reports, and never says what to start.
//!
//! rho runs one process per call, `<command> <verb>`, writes one request to
//! its stdin and reads one answer from its stdout:
//!
//! | Verb | Request | Answer | Read with |
//! | --- | --- | --- | --- |
//! | `describe` | [`DescribeRequest`] | [`Description`] | [`read_description`] |
//! | `list` | [`ListRequest`] | [`Listing`] | [`read_listing`] |
//!
//! An adapter that fails exits nonzero with a [`Failure`] ([`read_failure`]).
//!
//! The format is versioned by [`PROTOCOL`] and reads as the forge adapters'
//! does ([`crate::forge_adapter`]), with its scalars and its [`AnswerError`]:
//! a wrong value is an error that names its field, `null` is absent, and a
//! field rho does not know is ignored. [`OrLater`] marks the words a later
//! rho may add to. Text that other people wrote is never an error: a long
//! one is cut ([`LINE_MAX_CHARS`], [`TEXT_MAX_CHARS`]), so that nobody can
//! stop a watch with the title of an issue.
//!
//! [`schema::document`] is the format as JSON Schema, committed as
//! `schema/watch-adapter.json`.
//!
//! [`AnswerError`]: crate::forge_adapter::AnswerError
//! [`OrLater`]: crate::forge_adapter::OrLater

mod describe;
mod failure;
mod flow;
mod list;
mod order;
mod read;
mod rules;
pub mod schema;
mod text;

pub use describe::{ConfigField, DescribeRequest, Description, FieldType, ItemField};
pub use failure::{AdapterError, Failure, FailureKind};
pub use flow::{Flow, InvalidProgress, Next, Node, NodeState, Progress, Version, Wait, WaitFor};
pub use list::{FieldValue, Item, ItemState, ListRequest, Listing, NodeRef, Severity};
pub use read::{read_description, read_failure, read_listing};
pub use text::{Cursor, Id};

/// The version of the format, which an adapter names in its
/// [`Description`]. rho refuses an adapter that names another.
pub const PROTOCOL: u32 = 1;

/// The most characters rho keeps of a text it shows on one line, such as a
/// title or a note. It cuts a longer one, and reads a newline as a space.
pub const LINE_MAX_CHARS: usize = 300;

/// The most characters rho keeps of an item's `text`. It cuts a longer one.
pub const TEXT_MAX_CHARS: usize = 4_096;

/// The most calls of one read that rho makes before it uses what they gave.
/// If there is `more`, it goes on with the same read at its next turn.
pub const CALLS_MAX: usize = 20;

/// The most flows in one answer.
pub const FLOWS_MAX: usize = 200;

/// The most nodes in one flow.
pub const NODES_MAX: usize = 200;

/// The most versions in one flow.
pub const VERSIONS_MAX: usize = 50;
