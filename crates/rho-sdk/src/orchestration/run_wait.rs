//! Waits between a run's model requests, which may last minutes.

use std::future::Future;

use super::{accept_non_tool_command, forward_job_notice, Rho, RunControl};
use crate::Error;

/// Waits for the runtime's [`crate::ModelRequestGate`] to admit the next
/// model request of `session_id`. The run is served meanwhile: a job may be
/// what frees the capacity the gate waits for.
pub(super) async fn admit_request(
    runtime: &Rho,
    session_id: &crate::SessionId,
    control: &mut RunControl<'_>,
) -> Result<crate::ModelRequestPermit, Error> {
    let Some(gate) = runtime.model_request_gate.as_ref() else {
        return Ok(crate::ModelRequestPermit::free());
    };
    serving_run(control, gate.admit(session_id)).await
}

/// Awaits `work`, taking the run's commands and serving its background jobs
/// meanwhile, as a request in flight does. A cancel ends the wait at once
/// with [`Error::Cancelled`]. Results of jobs that finish are parked in
/// `control.pending_outputs`.
pub(super) async fn serving_run<T>(
    control: &mut RunControl<'_>,
    work: impl Future<Output = T>,
) -> Result<T, Error> {
    tokio::pin!(work);
    let mut commands_open = true;
    loop {
        tokio::select! {
            // A cancel wins over work ready in the same poll, so no
            // request starts after it.
            biased;
            () = control.cancellation.cancelled() => return Err(Error::Cancelled),
            output = &mut work => return Ok(output),
            command = control.commands.recv(), if commands_open => match command {
                Some(command) => accept_non_tool_command(command, control.steering),
                None => commands_open = false,
            },
            notice = control.async_jobs.poll_event() => {
                forward_job_notice(
                    notice,
                    control.pending_outputs,
                    control.hooks,
                    control.events,
                    control.cancellation,
                )
                .await?;
            }
        }
    }
}
