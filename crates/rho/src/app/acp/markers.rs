//! Rho's `_meta` markers on ACP v1 types, for what v1 cannot express. The
//! adapter speaks v1 (`updates.rs`); the ACP v2 boundary reads the markers
//! back to send v2's own fields, and strips them. A v1 host may ignore
//! them: each sits on a v1 shape that still says what happened.

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::Meta;
use serde_json::Value;

/// On a deleted file's diff: v1 diffs cannot tell it from an emptied one.
pub(super) const DELETED_FILE: &str = "rho/fileDeleted";

/// On the diff of the new file a move created, naming the source, whose
/// deletion the same call reports: v1 diffs have no move.
pub(super) const MOVED_FROM: &str = "rho/movedFrom";

/// On a call a cancel interrupted, which closes `failed`: v1 has no
/// `cancelled` tool status.
pub(super) const TOOL_CANCELLED: &str = "rho/toolCancelled";

/// `_meta` holding marker `key`.
pub(super) fn flag(key: &str) -> Meta {
    Meta::from_iter([(key.to_owned(), Value::Bool(true))])
}

/// `_meta` holding marker `key` naming `path`, or `None` for a path JSON
/// cannot hold.
pub(super) fn path(key: &str, path: &Path) -> Option<Meta> {
    let path = path.to_str()?;
    Some(Meta::from_iter([(key.to_owned(), Value::from(path))]))
}

/// Whether `meta` holds flag `key`, which it loses.
pub(super) fn take_flag(meta: &mut Option<Meta>, key: &str) -> bool {
    take(meta, key).is_some_and(|marker| marker == true)
}

/// The path marker `key` in `meta` names, which it loses.
pub(super) fn take_path(meta: &mut Option<Meta>, key: &str) -> Option<PathBuf> {
    take(meta, key)?.as_str().map(PathBuf::from)
}

/// Removes marker `key` from `meta`, and `meta` itself once empty.
fn take(meta: &mut Option<Meta>, key: &str) -> Option<Value> {
    let marker = meta.as_mut()?.remove(key);
    if meta.as_ref().is_some_and(Meta::is_empty) {
        *meta = None;
    }
    marker
}
