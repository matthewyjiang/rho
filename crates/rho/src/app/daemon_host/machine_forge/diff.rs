//! `rho/forge/diff`: what a pull request changes, read through the forge
//! that serves its host, for a person's client to show without a checkout
//! or a browser. All of it is read before the call answers, as the answer
//! names what the patch leaves out; the patch then goes out as a stream.

mod github;
mod listed;

use rho_protocol::{
    methods::{ForgeDiff, ForgeDiffParams, PullRequestId, FORGE_DIFF, FORGE_DIFF_MAX_BYTES},
    Caller, ErrorCode, HostStreamWriter, RpcError,
};

use super::{failed, log_call, serving::Login, spawn_stream, within_deadline, Machine};
use crate::app::pull_requests::{Changes, Cut, PrId, Runs};

/// Answers `rho/forge/diff`. A client that leaves before the answer ends
/// the `gh` or the adapter that reads for it.
pub(super) async fn diff(
    machine: &Machine,
    caller: Caller,
    params: ForgeDiffParams,
) -> Result<ForgeDiff, RpcError> {
    let ForgeDiffParams {
        mut pull_request,
        limit,
        ..
    } = params;
    pull_request.host.make_ascii_lowercase();
    let shown = format!("{}/{pull_request}", pull_request.host);
    tracing::info_span!("forge_diff", pull_request = %shown)
        .in_scope(|| log_call(&caller, FORGE_DIFF, None));
    if limit > FORGE_DIFF_MAX_BYTES {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "limit {limit} is past the most a diff streams, {FORGE_DIFF_MAX_BYTES} (FORGE_DIFF_MAX_BYTES)"
            ),
        ));
    }
    let read = tokio::select! {
        read = within_deadline(read(machine, &pull_request, limit)) => read?,
        () = caller.left() => return Err(failed("The client left before the forge answered.")),
    };
    let Some(Changes {
        head_oid,
        files,
        cut:
            Cut {
                patch,
                left_out,
                over,
                ..
            },
    }) = read
    else {
        return Ok(ForgeDiff::Unsupported);
    };
    tracing::debug!(
        pull_request = %shown,
        files,
        left_out = left_out.len(),
        bytes = patch.len(),
        "read what a pull request changes"
    );
    let stream = spawn_stream(&caller, |writer| send(patch, over, writer))?;
    Ok(ForgeDiff::Patch {
        head_oid,
        files,
        left_out,
        stream,
    })
}

/// What `pull_request` changes, or `None` when its forge's adapter can't
/// say.
async fn read(
    machine: &Machine,
    pull_request: &PullRequestId,
    limit: u64,
) -> Result<Option<Changes>, RpcError> {
    let host = pull_request.host.as_str();
    let login = Login::of(machine).await;
    match login.serving(machine, host).await? {
        Runs::Gh(program) => {
            let gh = login.locate(program, host).await?;
            let read = github::read(&gh, &login.environment, pull_request, limit).await;
            read.map(Some)
        }
        Runs::Adapter(adapter) => {
            let read = adapter.diff(&PrId::from(pull_request), limit).await;
            read.map_err(|error| failed(error.message))
        }
    }
}

async fn send(patch: Vec<u8>, over: bool, mut writer: HostStreamWriter) {
    // A client that closed the stream needs no end.
    if writer.write(patch).await.is_err() {
        return;
    }
    if over {
        writer.truncate();
    } else {
        writer.finish();
    }
}

#[cfg(all(test, unix))]
#[path = "diff_tests.rs"]
mod tests;
