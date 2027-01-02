//! Reads what an adapter printed, naming the field that is wrong.

use serde::{de::DeserializeOwned, Deserialize};

use super::{Acted, Description, Detail, Diff, Resolved, Status, Summary};

/// Why an adapter's answer does not read. The message may quote the answer,
/// so show it to the person and keep it out of logs.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}{message}", field.as_ref().map(|field| format!("`{field}`: ")).unwrap_or_default())]
#[non_exhaustive]
pub struct AnswerError {
    /// The field that is wrong, such as `checks[0].status`. Absent when the
    /// answer as a whole is, as when it is not JSON.
    pub field: Option<String>,
    pub message: String,
}

/// Reads what `describe` printed.
pub fn read_description(stdout: &[u8]) -> Result<Description, AnswerError> {
    #[derive(Deserialize)]
    struct Spoken {
        #[serde(deserialize_with = "super::answer::this_protocol")]
        #[allow(dead_code, reason = "read only to refuse another protocol")]
        protocol: u32,
    }
    // First the protocol alone: another one may shape the rest otherwise.
    read::<Spoken>(stdout)?;
    read(stdout)
}

/// Reads what `branch` printed: `None` when the branch has no pull request.
pub fn read_branch(stdout: &[u8]) -> Result<Option<Summary>, AnswerError> {
    read(stdout)
}

/// Reads what `summary` printed.
pub fn read_summary(stdout: &[u8]) -> Result<Summary, AnswerError> {
    read(stdout)
}

/// Reads what `detail` printed.
pub fn read_detail(stdout: &[u8]) -> Result<Detail, AnswerError> {
    // First as a summary, whose fields serde can't name once flattened, and
    // which loses to the detail those that both have.
    let summary = read_summary(stdout)?;
    let detail: Detail = read(stdout)?;
    Ok(Detail { summary, ..detail })
}

/// Reads what `diff` printed.
pub fn read_diff(stdout: &[u8]) -> Result<Diff, AnswerError> {
    read(stdout)
}

/// Reads what `resolve` printed: `None` when the reference is not one of
/// the forge's.
pub fn read_resolved(stdout: &[u8]) -> Result<Option<Resolved>, AnswerError> {
    read(stdout)
}

/// Reads what `status` printed.
pub fn read_status(stdout: &[u8]) -> Result<Status, AnswerError> {
    read(stdout)
}

/// Reads what `act` printed.
pub fn read_acted(stdout: &[u8]) -> Result<Acted, AnswerError> {
    read(stdout)
}

fn read<T: DeserializeOwned>(stdout: &[u8]) -> Result<T, AnswerError> {
    let mut json = serde_json::Deserializer::from_slice(stdout);
    let answer = serde_path_to_error::deserialize(&mut json).map_err(|error| {
        let field = error.path().to_string();
        AnswerError {
            field: (field != ".").then_some(field),
            message: error.into_inner().to_string(),
        }
    })?;
    // One value: more after it is an adapter's stray output.
    json.end().map_err(|error| AnswerError {
        field: None,
        message: error.to_string(),
    })?;
    Ok(answer)
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
