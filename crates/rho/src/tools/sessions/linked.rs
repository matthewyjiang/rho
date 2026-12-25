//! History on linked machines: which machines a `search` covers, and the
//! machine a `read`'s handle names. The session-control core asks them
//! (`session_control::evidence`), beside this machine's own search.

use std::{future::Future, path::Path};

use rho_sdk::{
    tool::{ToolError, ToolErrorKind},
    CancellationToken,
};

use super::{control, execution_error};
use crate::{
    app::session_control::{self, addressed::split_qualified, Caller, Covered, HistoryOn},
    session::search::{
        for_each_machine, merge, qualify_read, Answer, Machines, Request, LINKED_BUDGET,
    },
};

/// Where a call reads history.
pub(super) enum Place {
    /// On this machine alone.
    Here,
    /// A search, on each of these.
    Machines(Covered),
    /// A read, on this linked machine.
    Linked(HistoryOn),
}

impl Place {
    /// Whether this machine's history is read too.
    pub(super) fn is_here(&self) -> bool {
        match self {
            Self::Here => true,
            Self::Machines(covered) => covered.here,
            Self::Linked(_) => false,
        }
    }
}

/// Whether `request` names a machine, this one included.
pub(super) fn names_machine(request: &Request) -> bool {
    request.machine().is_some() || request.handle().and_then(split_qualified).is_some()
}

/// Where `request` of a session in `cwd` goes, whose history is in `root`,
/// as `caller` may reach it, and the request as that place takes it.
pub(super) fn place(
    request: Request,
    root: &Path,
    cwd: &Path,
    caller: impl FnOnce() -> Result<Caller, ToolError>,
) -> Result<(Place, Request), ToolError> {
    let machines = request.machines(root, cwd);
    if machines == Machines::Here && !names_machine(&request) {
        return Ok((Place::Here, request));
    }
    let (core, caller) = (session_control::shared(), caller()?);
    if let Some(handle) = request.handle() {
        let (on, handle) = core
            .history_of(&caller, handle)
            .map_err(control::tool_error)?;
        let place = on.map_or(Place::Here, Place::Linked);
        return Ok((place, request.of_handle(handle)));
    }
    let covered = core
        .covered(&caller, &machines)
        .map_err(control::tool_error)?;
    let place = if covered.is_here_alone() {
        Place::Here
    } else {
        Place::Machines(covered)
    };
    Ok((place, request))
}

/// Runs `request` at `place` and returns the tool's result, of at most
/// `budget` bytes. `here` runs a request on this machine, within the bytes
/// it is given.
pub(super) async fn run<Ran: Future<Output = Result<String, ToolError>>>(
    place: Place,
    request: Request,
    budget: usize,
    here: impl FnOnce(Request, usize) -> Ran,
    cancellation: &CancellationToken,
) -> Result<String, ToolError> {
    match place {
        // It heeds the cancellation itself, between files.
        Place::Here => here(request, budget).await,
        Place::Machines(covered) => {
            unless_cancelled(cancellation, search(covered, request, budget, here)).await
        }
        Place::Linked(on) => unless_cancelled(cancellation, read(&on, &request, budget)).await,
    }
}

/// `answer`, given up at once when the call is cancelled.
async fn unless_cancelled(
    cancellation: &CancellationToken,
    answer: impl Future<Output = Result<String, ToolError>>,
) -> Result<String, ToolError> {
    tokio::select! {
        answered = answer => answered,
        () = cancellation.cancelled() => Err(ToolError::new(ToolErrorKind::Cancelled, "cancelled")),
    }
}

/// Searches every machine of `covered` at once and puts what they found in
/// one list, which names each that could not answer. When none could, that
/// is the call's error.
async fn search<Ran: Future<Output = Result<String, ToolError>>>(
    covered: Covered,
    request: Request,
    budget: usize,
    here: impl FnOnce(Request, usize) -> Ran,
) -> Result<String, ToolError> {
    let arguments = for_each_machine(&request).map_err(execution_error)?;
    let own = async {
        let own = serde_json::from_value(arguments.clone().into()).map_err(unreadable)?;
        let result = here(own, LINKED_BUDGET).await?;
        serde_json::from_str(&result).map_err(unreadable)
    };
    let own = async {
        if !covered.here {
            return None;
        }
        Some(match own.await {
            Ok(result) => Answer::read(/*machine*/ None, result),
            Err(error) => Err(format!("this machine: {}", error.message())),
        })
    };
    let core = session_control::shared();
    let (own, (mut answers, mut gaps)) =
        tokio::join!(own, core.evidence_of_each(&covered, &arguments));
    match own {
        Some(Ok(own)) => answers.insert(0, own),
        Some(Err(why)) => gaps.not_searched.insert(0, why),
        None => {}
    }
    if answers.is_empty() {
        return Err(ToolError::new(
            ToolErrorKind::Execution,
            gaps.not_searched.join("\n"),
        ));
    }
    merge(&request, answers, gaps, budget).map_err(execution_error)
}

/// Reads the passage `request` names on the linked machine `on`.
async fn read(on: &HistoryOn, request: &Request, budget: usize) -> Result<String, ToolError> {
    let arguments = for_each_machine(request).map_err(execution_error)?;
    let result = session_control::shared()
        .evidence(on, arguments)
        .await
        .map_err(|error| ToolError::new(ToolErrorKind::Execution, on.said(&error)))?;
    qualify_read(&on.machine, result, budget).map_err(execution_error)
}

fn unreadable(error: serde_json::Error) -> ToolError {
    ToolError::new(ToolErrorKind::Execution, error.to_string())
}
