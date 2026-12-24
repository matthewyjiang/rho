//! Reads what an adapter printed, naming the field that is wrong.

use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{Map, Value};

use super::{
    Acted, AdapterError, Description, Detail, Failure, Resolved, Status, Summary, PROTOCOL,
};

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
    read_versioned::<_, PROTOCOL>(stdout)
}

/// Reads a `describe` of the format version `OURS`.
pub(crate) fn read_versioned<T: DeserializeOwned, const OURS: u32>(
    stdout: &[u8],
) -> Result<T, AnswerError> {
    #[derive(Deserialize)]
    struct Spoken<const OURS: u32> {
        #[serde(deserialize_with = "super::answer::this_protocol::<_, OURS>")]
        #[allow(dead_code, reason = "read only to refuse another protocol")]
        protocol: u32,
    }
    // First the protocol alone: another one may shape the rest otherwise.
    read::<Spoken<OURS>>(stdout)?;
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

/// Reads what `resolve` printed: `None` when the reference is not one of
/// the forge's.
pub fn read_resolved(stdout: &[u8]) -> Result<Option<Resolved>, AnswerError> {
    read(stdout)
}

/// Reads what `status` printed.
pub fn read_status(stdout: &[u8]) -> Result<Status, AnswerError> {
    read(stdout)
}

/// Reads what `act` printed. An error is one whatever the exit status, since
/// a script that forgets to exit nonzero must not pass for a merge.
pub fn read_acted(stdout: &[u8]) -> Result<Acted, AnswerError> {
    exited_well(stdout)?;
    Ok(Acted {})
}

/// Refuses an answer that holds an `error` though the adapter exited 0.
pub(crate) fn exited_well(stdout: &[u8]) -> Result<(), AnswerError> {
    let answer: Map<String, Value> = read(stdout)?;
    match answer.get("error") {
        None | Some(Value::Null) => Ok(()),
        Some(error) => Err(AnswerError {
            field: Some("error".to_owned()),
            message: match AdapterError::deserialize(error) {
                Ok(error) => error.message,
                Err(_) => "the adapter printed an error and exited 0".to_owned(),
            },
        }),
    }
}

/// Reads what an adapter that exited nonzero printed.
pub fn read_failure(stdout: &[u8]) -> Result<Failure, AnswerError> {
    read(stdout)
}

pub(crate) fn read<T: DeserializeOwned>(stdout: &[u8]) -> Result<T, AnswerError> {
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
