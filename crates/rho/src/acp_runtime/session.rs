//! Supervise one ACP process and funnel every outcome through one terminal write.

use super::{
    agent_tools::AgentTools,
    driver::{self, DriverOutcome},
    policy::{AcpAgentPolicy, AcpProtocol},
    transport::child_transport,
    turn::TurnClassification,
    v2::{self, V2Run},
    AcpSpawnPlan,
};
use crate::{
    cli_runtime::{
        agent_event::{render::EventRenderer, AgentEvent},
        parent_messages::{ParentMessage, ParentMessageInbox},
        read_log_tail,
        status_sink::StatusSink,
        stream_effect::TerminalResult,
        BeforeSpawn, CliExecutable, CliSessionOverrides, OwnedChild,
    },
    run_artifacts::RunArtifactIdentity,
    session_environment::Ambient,
    subagent::RunStatus,
};
use rho_tools::cancellation::RunCancellation;
use std::{
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::{
    process::{ChildStdin, ChildStdout},
    sync::watch,
};

/// Executor-facing inputs. ACP session ids are protocol metadata, not resume ids.
pub(crate) struct AcpSessionRequest {
    pub(crate) identity: RunArtifactIdentity,
    pub(crate) prompt: String,
    pub(crate) output_file: PathBuf,
    pub(crate) cwd: PathBuf,
    pub(crate) cancellation: RunCancellation,
    pub(crate) status_tx: Option<watch::Sender<RunStatus>>,
    pub(crate) started_status: Option<RunStatus>,
    pub(crate) parent_messages: Option<ParentMessageInbox>,
    pub(crate) overrides: CliSessionOverrides,
    /// The environment the agent runs in and is found on: its session's when
    /// the run launched (#1659).
    pub(crate) environment: Ambient,
}

pub(super) fn open_sink<P: AcpAgentPolicy>(
    request: &mut AcpSessionRequest,
    policy: &P,
) -> anyhow::Result<StatusSink> {
    let mut sink = match request.started_status.take() {
        Some(status) => StatusSink::continue_from(
            request.output_file.clone(),
            status,
            &request.prompt,
            request.status_tx.take(),
            &request.overrides,
            policy.rate_limit_recorder(),
            policy.label(),
        ),
        None => StatusSink::new(
            request.output_file.clone(),
            &request.identity,
            &request.prompt,
            request.status_tx.take(),
            policy.rate_limit_recorder(),
            policy.label(),
        ),
    }?;
    if let Some(observer) = request.overrides.observer.take() {
        sink.observed_by(observer);
    }
    Ok(sink)
}

fn prepare<P: AcpAgentPolicy>(request: &AcpSessionRequest, policy: &mut P) -> Result<(), String> {
    let run_dir = request
        .output_file
        .parent()
        .ok_or("acp: result path has no run directory")?;
    policy.prepare(run_dir)
}

/// The run's first prompt as the agent gets it: the overrides' preamble,
/// which nothing records, then the prompt; and the background results it
/// carries ahead of that, as a content block of their own, which show once
/// it is sent. Takes the results from the overrides.
fn sent_prompt(request: &mut AcpSessionRequest) -> (String, Option<ParentMessage>) {
    let prompt = match &request.overrides.preamble {
        Some(preamble) => format!("{preamble}\n\n{}", request.prompt),
        None => request.prompt.clone(),
    };
    (prompt, request.overrides.prompt_results.take())
}

pub(super) async fn run_child<P: AcpAgentPolicy>(
    request: &mut AcpSessionRequest,
    mut policy: P,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) -> Result<DriverOutcome, String> {
    if request.cancellation.is_cancelled() {
        return Ok(stopped());
    }
    prepare(request, &mut policy)?;
    let (prompt, mut prompt_results) = sent_prompt(request);
    let executable = match request.overrides.executable.take() {
        Some(executable) => executable,
        None => policy.resolve_executable(&request.environment)?,
    };
    let log_path = policy.log_path(&request.output_file);
    let program = policy.label().program;
    let mut protocol = policy.protocol();
    // Shared with the connection after setup; callers keep no mutable
    // policy while the agent is running.
    let policy = Arc::new(Mutex::new(policy));
    loop {
        let plan = policy.lock().expect("ACP policy").spawn_plan()?;
        let log = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .await
            .map_err(|source| format!("{program}: could not open log file: {source}"))?
            .into_std()
            .await;
        let (mut child, stdin, stdout) = spawn_agent(
            program,
            &executable,
            plan,
            log.into(),
            request.overrides.before_spawn.as_ref(),
            &request.environment,
        )?;
        let (outcome, exit) = {
            let driver = drive(
                protocol,
                child_transport(stdin, stdout, program),
                Arc::clone(&policy),
                driver::DriverContext {
                    prompt: &prompt,
                    cwd: &request.cwd,
                    resume: request.overrides.resume.as_deref(),
                    cancellation: &request.cancellation,
                    inbox: &mut request.parent_messages,
                    renderer: &mut *renderer,
                    sink: &mut *sink,
                    person: request.overrides.person.as_ref(),
                    prompt_results: &mut prompt_results,
                },
                request.overrides.agent_tools.clone(),
            );
            tokio::pin!(driver);
            // Observe leader exit alongside the protocol: a descendant can inherit
            // stdout, so EOF alone may never come. OwnedChild::wait kills the rest of
            // the group, which closes the pipe; the driver then drains what was already
            // sent (a buffered stop reason still wins) and reports the closed transport.
            tokio::select! {
                outcome = &mut driver => (outcome, None),
                status = child.wait() => (driver.await, Some(status)),
            }
        };
        if exit.is_none() {
            // An ACP agent need not exit on stdin EOF after a turn (a recorded one
            // never did within 10 s, 10/10 runs; see the commit that removed the
            // cursor runtime). Always terminate, even on success; OwnedChild gives
            // 200 ms then kills the tree.
            child.terminate().await;
        }
        let tail = read_log_tail(&log_path).await;
        let outcome = outcome.map_err(|source| {
            let source = match exit {
                Some(Ok(status)) => format!("{source} ({program} exited: {status})"),
                Some(Err(wait)) => format!("{source} ({program} wait failed: {wait})"),
                None => source,
            };
            if tail.is_empty() {
                source
            } else {
                format!("{source}: {tail}")
            }
        })?;
        match outcome {
            V2Run::Ran(outcome) => return Ok(outcome),
            V2Run::SpeaksV1 => protocol = fall_back_to_v1(renderer, sink),
        }
    }
}

/// Runs one connection to an agent process on `protocol`.
async fn drive<P: AcpAgentPolicy>(
    protocol: AcpProtocol,
    transport: impl agent_client_protocol::ConnectTo<agent_client_protocol::Client> + 'static,
    policy: Arc<Mutex<P>>,
    context: driver::DriverContext<'_>,
    tools: Option<Arc<dyn AgentTools>>,
) -> Result<V2Run, String> {
    match protocol {
        AcpProtocol::V1 => driver::run(transport, policy, context, tools)
            .await
            .map(V2Run::Ran),
        AcpProtocol::V2 => v2::run(transport, policy, context, tools).await,
    }
}

/// The agent answered v1 to a v2 `initialize`: the run starts it again on
/// v1, and says so, since it then runs without what v2 adds.
fn fall_back_to_v1(renderer: &mut EventRenderer, sink: &mut StatusSink) -> AcpProtocol {
    driver::render(
        renderer,
        sink,
        AgentEvent::Notice(
            "acp: the agent speaks ACP v1 only, so rho runs it on v1; a newer version of it may speak v2"
                .into(),
        ),
    );
    AcpProtocol::V1
}

/// Spawn the agent from its plan with piped protocol stdio, returning the
/// child and its taken stdin/stdout. `stderr` is where the agent's log goes.
/// The agent gets all of `environment`, credentials included, since it signs
/// in and runs commands itself, then the plan's overrides (#1659).
pub(super) fn spawn_agent(
    program: &str,
    executable: &CliExecutable,
    plan: AcpSpawnPlan,
    stderr: Stdio,
    before_spawn: Option<&BeforeSpawn>,
    environment: &Ambient,
) -> Result<(OwnedChild, ChildStdin, ChildStdout), String> {
    let AcpSpawnPlan { argv, cwd, env } = plan;
    let mut command = executable
        .try_command(&argv)
        .map_err(|source| format!("{program}: {source}"))?;
    environment.apply_full(&mut command);
    command
        .current_dir(cwd)
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .kill_on_drop(true);
    if let Some(before_spawn) = before_spawn {
        before_spawn(&mut command).map_err(|source| {
            format!("{program}: frozen executable changed before spawn: {source}")
        })?;
    }
    let mut child = OwnedChild::spawn(command).map_err(|source| {
        format!(
            "{program}: failed to spawn `{}`: {source}",
            executable.display()
        )
    })?;
    let stdin = child
        .stdin()
        .ok_or_else(|| format!("{program}: missing child stdin"))?;
    let stdout = child
        .stdout()
        .ok_or_else(|| format!("{program}: missing child stdout"))?;
    Ok((child, stdin, stdout))
}

fn stopped() -> DriverOutcome {
    DriverOutcome {
        classification: TurnClassification::Stopped,
        session_id: None,
        result_text: String::new(),
        turns: 0,
    }
}

/// Records what the run's end shows of its calls, however it ended
/// ([`EventRenderer::run_ended`]), before its end is settled.
pub(super) fn run_ended(renderer: &mut EventRenderer, sink: &mut StatusSink) {
    for effect in renderer.run_ended() {
        sink.apply_effect(effect);
    }
}

/// Every setup, transport, turn, or cancellation outcome reaches exactly one
/// terminal sink method. No driver branch writes a terminal artifact itself.
pub(super) async fn settle(mut sink: StatusSink, outcome: Result<DriverOutcome, String>) {
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            sink.fail(error).await;
            return;
        }
    };
    let terminal = TerminalResult {
        result_text: outcome.result_text,
        session_id: outcome.session_id,
        turns: outcome.turns,
    };
    match (
        &outcome.classification,
        outcome.classification.failure_detail(),
    ) {
        (TurnClassification::Success, _) => sink.succeed(&terminal).await,
        (TurnClassification::Stopped, _) => sink.stop("cancelled", &terminal).await,
        (TurnClassification::Failure { .. } | TurnClassification::Invalid, detail) => {
            let detail = detail.expect("a failed turn has a detail");
            sink.fail_turn(&terminal, detail).await;
        }
    }
}

/// Same artifact boundary as production, replacing only the physical
/// transport: each agent process is a channel `connect` opens.
#[cfg(test)]
pub(super) async fn run_on_channels<P: AcpAgentPolicy>(
    mut request: AcpSessionRequest,
    mut policy: P,
    mut connect: impl FnMut() -> agent_client_protocol::Channel,
) -> anyhow::Result<()> {
    let mut sink = open_sink(&mut request, &policy)?;
    let mut renderer = EventRenderer::new(request.cwd.clone());
    let outcome = match prepare(&request, &mut policy) {
        Ok(()) => {
            let (prompt, mut prompt_results) = sent_prompt(&mut request);
            let mut protocol = policy.protocol();
            let policy = Arc::new(Mutex::new(policy));
            loop {
                let outcome = drive(
                    protocol,
                    connect(),
                    Arc::clone(&policy),
                    driver::DriverContext {
                        prompt: &prompt,
                        cwd: &request.cwd,
                        resume: request.overrides.resume.as_deref(),
                        cancellation: &request.cancellation,
                        inbox: &mut request.parent_messages,
                        renderer: &mut renderer,
                        sink: &mut sink,
                        person: request.overrides.person.as_ref(),
                        prompt_results: &mut prompt_results,
                    },
                    request.overrides.agent_tools.clone(),
                )
                .await;
                match outcome {
                    Ok(V2Run::Ran(outcome)) => break Ok(outcome),
                    Ok(V2Run::SpeaksV1) => protocol = fall_back_to_v1(&mut renderer, &mut sink),
                    Err(error) => break Err(error),
                }
            }
        }
        Err(error) => Err(error),
    };
    run_ended(&mut renderer, &mut sink);
    if let Some(inbox) = request.parent_messages.as_ref() {
        inbox.seal();
    }
    settle(sink, outcome).await;
    Ok(())
}

/// [`run_on_channels`] for an agent that is one process.
#[cfg(test)]
pub(super) async fn run_on_channel<P: AcpAgentPolicy>(
    request: AcpSessionRequest,
    policy: P,
    channel: agent_client_protocol::Channel,
) -> anyhow::Result<()> {
    let mut channel = Some(channel);
    run_on_channels(request, policy, move || {
        channel.take().expect("a one-process agent connects once")
    })
    .await
}
