//! Lets a test have another program save a file while this thread replaces or
//! removes it, at moments no test could hit otherwise.

use std::{cell::RefCell, io, path::Path};

use super::{ReplaceError, Replacement};

type Strand = Box<dyn FnOnce(&Path)>;

thread_local! {
    static BEFORE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static STRAND: RefCell<Option<Strand>> = const { RefCell::new(None) };
}

/// Runs `save` as this thread next replaces or removes a file, after rho read
/// it.
pub(crate) fn before_next(save: impl FnOnce() + 'static) {
    BEFORE.set(Some(Box::new(save)));
}

/// Makes this thread's next replacement that is done fail as
/// [`ReplaceError::Stranded`], with the new contents in place, after `save`
/// changed the file.
pub(crate) fn strand_next(save: impl FnOnce(&Path) + 'static) {
    STRAND.set(Some(Box::new(save)));
}

pub(super) fn save() {
    if let Some(save) = BEFORE.take() {
        save();
    }
}

pub(super) fn strand(
    path: &Path,
    replaced: Result<Replacement, ReplaceError>,
) -> Result<Replacement, ReplaceError> {
    if !matches!(replaced, Ok(Replacement::Done)) {
        return replaced;
    }
    let Some(save) = STRAND.take() else {
        return replaced;
    };
    save(path);
    Err(ReplaceError::Stranded {
        kept: path.with_extension("kept"),
        error: io::Error::other("another program has it open"),
    })
}
