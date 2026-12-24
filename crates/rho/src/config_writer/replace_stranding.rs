//! Lets a test have a replacement fail after the new contents are in place,
//! which takes another program at two exact moments.

use std::{cell::RefCell, io, path::Path};

use super::{ReplaceError, Replacement};

type Meanwhile = Box<dyn FnOnce(&Path)>;

thread_local! {
    static NEXT: RefCell<Option<Meanwhile>> = const { RefCell::new(None) };
}

/// Makes this thread's next replacement that is done fail as
/// [`ReplaceError::Stranded`], after `meanwhile` changed the file as another
/// program would.
pub(crate) fn strand_next(meanwhile: impl FnOnce(&Path) + 'static) {
    NEXT.set(Some(Box::new(meanwhile)));
}

pub(super) fn apply(
    path: &Path,
    replaced: Result<Replacement, ReplaceError>,
) -> Result<Replacement, ReplaceError> {
    if !matches!(replaced, Ok(Replacement::Done)) {
        return replaced;
    }
    let Some(meanwhile) = NEXT.take() else {
        return replaced;
    };
    meanwhile(path);
    Err(ReplaceError::Stranded {
        kept: path.with_extension("kept"),
        error: io::Error::other("another program has it open"),
    })
}
