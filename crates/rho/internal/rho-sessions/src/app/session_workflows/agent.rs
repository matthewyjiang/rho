use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use crate::app::{
    agent_concurrency::QueuePlace,
    agent_executor::{AgentExecutor, FrozenAgentLaunchRequest},
    headless_host::ChildSession,
    subagent_pool::{child_events, ChildObserver, StartedSubagent},
};
use rho_other_agents::subagent::RunState;
use rho_workflow::{ArtifactObservation, NodeTerminalState, ValidatedOutputRef, WorkflowValue};

use rho_workflow::driver::{
    artifacts::{write_artifact, write_artifact_with_observation},
    AgentInvocation, AgentSession, CleanupCause, NodeExecutionRequest, NodeExecutionResult,
    NodeProgressReporter, NodeProgressUpdate, RuntimeError, WorkflowExecutionFuture,
    WorkflowNodeExecutor,
};

pub(super) struct WorkflowAgentExecutor {
    executor: Arc<AgentExecutor>,
    /// Hears of each node's run, when the host shares its pool.
    observer: Option<Arc<dyn ChildObserver>>,
    custom_providers: Arc<[String]>,
}

impl WorkflowAgentExecutor {
    pub(super) fn new(
        executor: Arc<AgentExecutor>,
        observer: Option<Arc<dyn ChildObserver>>,
        custom_providers: Arc<[String]>,
    ) -> Self {
        Self {
            executor,
            observer,
            custom_providers,
        }
    }
}

/// What a node that never left the line was waiting on, for its error.
fn waiting_on(place: Option<QueuePlace>) -> String {
    match place {
        Some(QueuePlace {
            budget,
            limit,
            position,
        }) => format!(
            "{} (limit {limit}) at position {position}",
            budget.setting()
        ),
        None => "agent capacity".into(),
    }
}

impl WorkflowNodeExecutor<AgentInvocation> for WorkflowAgentExecutor {
    fn execute<'a>(
        &'a self,
        request: NodeExecutionRequest<AgentInvocation>,
    ) -> WorkflowExecutionFuture<'a> {
        Box::pin(
            rho_providers::provider::scope_custom_openai_compatible_providers(
                self.custom_providers.clone(),
                self.execute_agent(request),
            ),
        )
    }
}

impl WorkflowAgentExecutor {
    async fn execute_agent(
        &self,
        request: NodeExecutionRequest<AgentInvocation>,
    ) -> Result<NodeExecutionResult, RuntimeError> {
        let prepared = &request.invocation;
        let AgentInvocation {
            agent,
            prompt,
            session,
        } = &prepared.execution;
        let agent_directory = request.attempt_directory.join("agent");
        let run_directory = &request.run_directory;
        rho_workflow::ensure_directory_beneath(
            run_directory,
            agent_directory
                .strip_prefix(run_directory)
                .map_err(|_| RuntimeError::UnsafeArtifact(agent_directory.clone()))?,
        )?;
        let output_file = agent_directory.join(rho_other_agents::subagent::RESULT_FILE_NAME);
        let run_id = format!(
            "workflow:{}:{}:{}",
            request.run_id, request.node, request.attempt
        );
        let (events, followed) = child_events(self.observer.as_ref());
        let mut handle = self
            .executor
            .spawn_frozen(FrozenAgentLaunchRequest {
                agent: agent.as_ref().clone(),
                prompt: prompt.clone(),
                run_id: run_id.clone(),
                output_file: output_file.clone(),
                hook_host_labels: rho_sdk::hooks::HookHostLabels::new()
                    .label("workflow_run_id", request.run_id.to_string())
                    .label("plan_digest", request.plan_digest.0.clone())
                    .label("node_id", request.node.to_string())
                    .label("attempt", request.attempt.to_string()),
                session: session.clone().map(|session| match session {
                    AgentSession::New(id) => ChildSession::New(id),
                    AgentSession::Reopen(id) => ChildSession::Reopen(id),
                }),
                events,
            })
            .map_err(|error| RuntimeError::Executor(error.to_string()))?;
        if let Some(observer) = &self.observer {
            observer.subagent_started(StartedSubagent::of(
                run_id,
                self.executor.cwd().to_path_buf(),
                &handle,
                followed,
                crate::title::placeholder(prompt),
            ));
        }
        if let Some(progress) = &request.progress {
            progress.message(format!("starting agent {}", agent.agent_id));
        }
        // One timeout from spawn, so the checkout lock the node already holds
        // is given back within it even while the node waits for capacity.
        let deadline = tokio::time::sleep(Duration::from_secs(prepared.timeout_seconds));
        tokio::pin!(deadline);
        let mut status_rx = handle.clone_status_watch();
        let mut last_report = String::new();
        let status = loop {
            tokio::select! {
                biased;
                () = request.cancellation.cancelled() => {
                    return stop_agent(
                        &mut handle,
                        AgentStopReason::Cancellation,
                        agent_cleanup_limit(),
                    ).await;
                }
                () = &mut deadline => {
                    let queued = handle.status().state == RunState::Queued;
                    let place = handle.queue().place();
                    let stopped = stop_agent(
                        &mut handle,
                        AgentStopReason::Timeout,
                        agent_cleanup_limit(),
                    ).await?;
                    // A node that never got capacity says which budget it
                    // waited on, not just that it timed out.
                    if queued {
                        return Err(RuntimeError::AgentBudgetTimeout {
                            timeout_seconds: prepared.timeout_seconds,
                            waiting_on: waiting_on(place),
                        });
                    }
                    return Ok(stopped);
                }
                status = handle.wait() => break status,
                changed = status_rx.changed() => {
                    if changed.is_err() {
                        continue;
                    }
                    let current = status_rx.borrow().clone();
                    if let Some(progress) = &request.progress {
                        report_agent_progress(progress, &current, &mut last_report);
                    }
                }
            }
        };
        let outcome = match status.state {
            RunState::Ok => NodeTerminalState::Success,
            RunState::Stopped => NodeTerminalState::Cancellation,
            RunState::Error | RunState::Queued | RunState::Starting | RunState::Running => {
                NodeTerminalState::Failure
            }
        };
        let mut result = NodeExecutionResult::terminal(outcome);
        let Some(answer) = status.result else {
            if prepared.output.is_some() {
                result.outcome = NodeTerminalState::Failure;
            }
            return Ok(result);
        };
        let max_output_bytes = usize::try_from(prepared.max_output_bytes).map_err(|_| {
            RuntimeError::Data(format!(
                "node '{}' output limit does not fit this platform",
                request.node
            ))
        })?;
        let retained = rho_sdk::floor_char_boundary(&answer, max_output_bytes);
        let answer_truncated = retained < answer.len();
        let answer_artifact = write_artifact_with_observation(
            run_directory,
            &agent_directory.join("answer.txt"),
            &answer.as_bytes()[..retained],
            if answer_truncated {
                ArtifactObservation::Truncated {
                    observed_bytes_at_least: answer.len() as u64,
                }
            } else {
                ArtifactObservation::Complete {
                    observed_bytes: answer.len() as u64,
                }
            },
        )?;
        result.artifacts.answer = Some(answer_artifact);
        // What a failed run leaves, as an answer a content filter stopped, is
        // no output, even if it fits the schema.
        let schema = prepared
            .output
            .as_ref()
            .filter(|_| outcome != NodeTerminalState::Failure);
        if let Some(schema) = schema {
            if answer_truncated {
                result.outcome = NodeTerminalState::Failure;
                return Ok(result);
            }
            let parsed = serde_json::from_str(&answer)
                .map_err(RuntimeError::from)
                .and_then(|json| WorkflowValue::from_json(json).map_err(RuntimeError::from))
                .and_then(|value| {
                    schema.validate_value(&value)?;
                    Ok(value)
                });
            match parsed {
                Ok(value) => {
                    let artifact = write_artifact(
                        run_directory,
                        &request.attempt_directory.join("output.json"),
                        &serde_json::to_vec_pretty(&value)?,
                    )?;
                    result.artifacts.structured_output = Some(artifact.clone());
                    result.structured_output = Some(ValidatedOutputRef { artifact, value });
                }
                Err(error) => {
                    if let Some(progress) = &request.progress {
                        progress.message(error.to_string());
                    }
                    result.outcome = NodeTerminalState::Failure;
                }
            }
        }
        Ok(result)
    }
}

fn agent_cleanup_limit() -> Duration {
    Duration::from_millis(2_500)
}

fn report_agent_progress(
    progress: &NodeProgressReporter,
    status: &rho_other_agents::subagent::RunStatus,
    last_report: &mut String,
) {
    let message = status
        .last_activity
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or("working");
    let detail = status
        .last_text
        .as_deref()
        .map(last_nonempty_line)
        .filter(|value| !value.is_empty())
        .map(|value| truncate_chars(&value, 120));
    let fingerprint = match &detail {
        Some(detail) => format!("{message}\0{detail}"),
        None => message.to_owned(),
    };
    if fingerprint == *last_report {
        return;
    }
    *last_report = fingerprint;
    progress.report(NodeProgressUpdate {
        message: message.to_owned(),
        detail,
        completed: (status.turns > 0).then_some(status.turns),
        total: None,
    });
}

fn last_nonempty_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}

pub(super) fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out = text
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    out.push('…');
    out
}

type AgentCleanupFuture<'a> =
    Pin<Box<dyn Future<Output = rho_other_agents::subagent::RunStatus> + Send + 'a>>;

/// A cancelled agent execution whose terminal state can be confirmed.
trait AgentCleanupHandle {
    fn cancel(&self);
    fn wait(&mut self) -> AgentCleanupFuture<'_>;
}

impl AgentCleanupHandle for crate::app::agent_executor::AgentRunHandle {
    fn cancel(&self) {
        crate::app::agent_executor::AgentRunHandle::cancel(self);
    }

    fn wait(&mut self) -> AgentCleanupFuture<'_> {
        Box::pin(crate::app::agent_executor::AgentRunHandle::wait(self))
    }
}

#[derive(Clone, Copy)]
enum AgentStopReason {
    Cancellation,
    Timeout,
}

async fn stop_agent(
    handle: &mut impl AgentCleanupHandle,
    reason: AgentStopReason,
    limit: Duration,
) -> Result<NodeExecutionResult, RuntimeError> {
    handle.cancel();
    match tokio::time::timeout(limit, handle.wait()).await {
        Ok(status) if status.state.is_terminal() => {
            Ok(NodeExecutionResult::terminal(match reason {
                AgentStopReason::Cancellation => NodeTerminalState::Cancellation,
                AgentStopReason::Timeout => NodeTerminalState::Failure,
            }))
        }
        Ok(_) | Err(_) => Err(RuntimeError::CleanupUncertain {
            cause: match reason {
                AgentStopReason::Cancellation => CleanupCause::Cancellation,
                AgentStopReason::Timeout => CleanupCause::Timeout,
            },
        }),
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
