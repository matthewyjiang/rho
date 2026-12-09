use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Complete UTF-8 file contents before and after a successful tool mutation.
///
/// This is host-facing presentation data, not model output or a unified patch.
/// Producers should use the resolved absolute path and the text actually read
/// and committed by the mutation, rather than reading the file again afterward.
/// Clones share the text so event subscribers do not copy entire files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFileChange {
    path: PathBuf,
    old_text: Option<Arc<str>>,
    new_text: Arc<str>,
    deleted: bool,
    moved_from: Option<PathBuf>,
}

impl ToolFileChange {
    /// Its contents, filtered; paths stay.
    pub(crate) fn filter_text(self, filter: &super::text_filter::TextFilter) -> Self {
        let Self {
            path,
            old_text,
            new_text,
            deleted,
            moved_from,
        } = self;
        Self {
            path,
            old_text: old_text.map(|text| filter.shared(text)),
            new_text: filter.shared(new_text),
            deleted,
            moved_from,
        }
    }

    /// A newly created file. Its original contents are absent, not empty.
    pub fn created(path: impl Into<PathBuf>, new_text: impl Into<Arc<str>>) -> Self {
        Self {
            path: path.into(),
            old_text: None,
            new_text: new_text.into(),
            deleted: false,
            moved_from: None,
        }
    }

    /// The new file at `path` that a move of the file at `from` created,
    /// with contents `new_text` after any edit the move made. Report the
    /// source as [`Self::deleted`] beside it: a consumer that ignores
    /// [`Self::moved_from`] then still sees every path the move changed.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-sdk): report a move as one moved change that carries
    /// the source's text as `old_text`, and stop reporting the source
    /// deleted beside it.
    ///
    /// Consumers that predate moves read `file_changes` as a list of
    /// deletions, creations and edits, so until then the source's deletion
    /// stays, and the move's old text lives only on it.
    pub fn moved(
        from: impl Into<PathBuf>,
        path: impl Into<PathBuf>,
        new_text: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            moved_from: Some(from.into()),
            ..Self::created(path, new_text)
        }
    }

    /// An existing file rewritten with complete replacement contents.
    pub fn modified(
        path: impl Into<PathBuf>,
        old_text: impl Into<Arc<str>>,
        new_text: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            path: path.into(),
            old_text: Some(old_text.into()),
            new_text: new_text.into(),
            deleted: false,
            moved_from: None,
        }
    }

    /// A deleted file. Its replacement contents are empty, and
    /// [`Self::is_deleted`] tells it from a file emptied in place.
    pub fn deleted(path: impl Into<PathBuf>, old_text: impl Into<Arc<str>>) -> Self {
        Self {
            deleted: true,
            ..Self::modified(path, old_text, "")
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `None` means the file did not exist before the mutation.
    pub fn old_text(&self) -> Option<&str> {
        self.old_text.as_deref()
    }

    pub fn new_text(&self) -> &str {
        &self.new_text
    }

    /// Whether the mutation removed the file rather than rewriting it.
    pub fn is_deleted(&self) -> bool {
        self.deleted
    }

    /// The path a moved file came from; `None` for every change but
    /// [`Self::moved`].
    pub fn moved_from(&self) -> Option<&Path> {
        self.moved_from.as_deref()
    }
}
