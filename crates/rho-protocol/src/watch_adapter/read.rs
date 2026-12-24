//! Reads what an adapter printed, naming the field that is wrong.

use super::{rules, Description, Failure, Listing, PROTOCOL};
use crate::forge_adapter::{exited_well, read, read_versioned, AnswerError};

/// Reads what `describe` printed.
pub fn read_description(stdout: &[u8]) -> Result<Description, AnswerError> {
    let description = read_versioned::<_, PROTOCOL>(stdout)?;
    rules::description(&description)?;
    Ok(description)
}

/// Reads what `list` printed. An error is one whatever the exit status,
/// since a script that forgets to exit nonzero must not read as "nothing is
/// there".
pub fn read_listing(stdout: &[u8]) -> Result<Listing, AnswerError> {
    exited_well(stdout)?;
    let listing = read(stdout)?;
    rules::listing(&listing)?;
    Ok(listing)
}

/// Reads what an adapter that exited nonzero printed.
pub fn read_failure(stdout: &[u8]) -> Result<Failure, AnswerError> {
    read(stdout)
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
