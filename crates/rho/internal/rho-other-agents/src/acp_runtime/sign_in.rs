//! How a run says that it failed because nobody is signed in to its agent.

use std::path::Path;

use rho_tools::cancellation::RunCancellation;

use super::{driver::DriverOutcome, turn::TurnClassification};
use crate::{
    ambient::Ambient,
    cli_runtime::{status_sink::StatusSink, CliExecutable},
    runtime_sign_in::SignIn,
};

/// `outcome`, said in Rho's words and typed in `sink` if the run failed
/// because nobody is signed in to its agent: the agent said so, or its
/// `executable`, when set, says so now of a failure that gave another reason.
/// What the agent said is not quoted, since it may name an account.
pub(super) async fn say_signed_out(
    outcome: Result<DriverOutcome, String>,
    sign_in: SignIn,
    executable: Option<&CliExecutable>,
    workspace: &Path,
    environment: &Ambient,
    cancellation: &RunCancellation,
    sink: &mut StatusSink,
) -> Result<DriverOutcome, String> {
    let agent_says_so = match &outcome {
        Ok(ended) => match ended.classification {
            TurnClassification::AgentFailed { wants_sign_in, .. } => wants_sign_in,
            _ => return outcome,
        },
        Err(_) => sink.agent_wants_sign_in(),
    };
    let signed_out = match (agent_says_so, sink.failure(), executable) {
        (true, _, _) => true,
        // It failed for a reason already known, or cannot be asked.
        (false, Some(_), _) | (false, None, None) => false,
        // The project may have credentials the check does not see.
        (false, None, Some(_)) if sign_in.project_may_replace_it(workspace, environment) => false,
        (false, None, Some(executable)) => tokio::select! {
            biased;
            () = cancellation.cancelled() => false,
            missing = sign_in.is_known_missing(executable, environment) => missing,
        },
    };
    if !signed_out {
        return outcome;
    }
    tracing::info!(target: "rho_coding_agent::acp_runtime::sign_in",
        ?sign_in,
        agent_says_so,
        "a run failed for want of a sign-in"
    );
    sink.sign_in_required();
    let message = sign_in.signed_out(environment);
    match outcome {
        Ok(ended) => Ok(DriverOutcome {
            classification: TurnClassification::SignedOut { message },
            ..ended
        }),
        Err(_) => Err(message),
    }
}

#[cfg(test)]
#[path = "sign_in_tests.rs"]
mod tests;
