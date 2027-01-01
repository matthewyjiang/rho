//! Supervise one ACP process and funnel every outcome through one terminal write.

use super::{
    adapters::{Adapter, ADAPTERS},
    driver::{self, DriverOutcome},
    policy::{AcpAgentPolicy, AcpProtocol},
    sign_in::say_signed_out,
    transport::child_transport,
    turn::TurnClassification,
    v2::{self, Driven},
    AcpSpawnPlan,
};
use crate::{
    ambient::Ambient,
    cli_runtime::{
        after_compaction::AfterCompaction,
        agent_event::{render::EventRenderer, AgentEvent},
        parent_messages::{ParentMessage, ParentMessageInbox},
        read_log_from, read_log_tail,
        status_sink::StatusSink,
        stream_effect::TerminalResult,
        BeforeSpawn, CliExecutable, CliPrompt, CliSessionOverrides, OwnedChild, PromptKind,
    },
    run_artifacts::RunArtifactIdentity,
    subagent::RunStatus,
};
use rho_tools::cancellation::RunCancellation;
use std::{
    ops::ControlFlow,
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
    pub(crate) prompt: CliPrompt,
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
/// which nothing records, then the prompt; and what it carries ahead of
/// that, each a content block of its own, which shows once it is sent: the
/// message owed after a compaction, and the background results, which it
/// takes from the overrides. A command of the agent's goes alone, and what
/// it would carry stays with the overrides, undelivered.
fn sent_prompt(request: &mut AcpSessionRequest) -> SentPrompt {
    if request.overrides.prompt_kind == PromptKind::Command {
        if let Some(after) = &mut request.overrides.after_compaction {
            after.defer_to_next_run = true;
        }
        return SentPrompt {
            prompt: request.prompt.clone(),
            carried: Vec::new(),
        };
    }
    let prompt = match &request.overrides.preamble {
        Some(preamble) => request.prompt.with_preamble(preamble),
        None => request.prompt.clone(),
    };
    let owed = request
        .overrides
        .after_compaction
        .as_mut()
        .filter(|after| after.is_owed())
        .map(AfterCompaction::message);
    SentPrompt {
        prompt,
        carried: owed
            .into_iter()
            .chain(request.overrides.prompt_results.take())
            .collect(),
    }
}

/// The run's first prompt ([`sent_prompt`]). What it carries stays here until
/// a prompt takes it, so an agent process that never prompted, as one
/// that answered v1 to v2, leaves it for the next.
struct SentPrompt {
    prompt: CliPrompt,
    carried: Vec<ParentMessage>,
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
    let mut prompt = sent_prompt(request);
    // A frozen launch's executable is a handle whose path (`/proc/self/fd/N`)
    // names no adapter, so it has no place in the adapter cache.
    let (executable, cached) = match request.overrides.executable.take() {
        Some(executable) => (executable, false),
        None => (policy.resolve_executable(&request.environment)?, true),
    };
    let log_path = policy.log_path(&request.output_file);
    let asked = policy.protocol();
    let sign_in = policy.sign_in();
    // Shared with the connection after setup; callers keep no mutable
    // policy while the agent is running.
    let policy = Arc::new(Mutex::new(policy));
    let mut run = Run {
        request,
        prompt: &mut prompt,
        renderer,
        sink,
        adapter: cached.then(|| Adapter {
            cache: &ADAPTERS,
            path: executable.path(),
        }),
    };
    let mut protocol = start_on(asked, &mut run);
    let outcome = loop {
        let driven = run_process(protocol, &policy, &mut run, &executable, &log_path).await;
        match driven.map(|driven| after_process(protocol, driven, &mut run)) {
            Ok(ControlFlow::Break(outcome)) => break outcome,
            Ok(ControlFlow::Continue(next)) => protocol = next,
            Err(error) => break Err(error),
        }
    };
    if let Some(message) = request
        .overrides
        .host_failure
        .take()
        .and_then(|mut cause| cause.try_recv().ok())
    {
        let mut ended = outcome.map_err(|_| message.clone())?;
        if matches!(ended.classification, TurnClassification::Stopped) {
            ended.classification = TurnClassification::AgentFailed {
                message: Some(message),
                wants_sign_in: false,
            };
        }
        return Ok(ended);
    }
    match sign_in {
        Some(sign_in) => {
            // A frozen executable runs only as its launch checked it.
            let checkable = cached.then_some(&executable);
            say_signed_out(
                outcome,
                sign_in,
                checkable,
                &request.cwd,
                &request.environment,
                &request.cancellation,
                sink,
            )
            .await
        }
        None => outcome,
    }
}

/// Runs one agent process on `protocol`, from spawn to terminate.
async fn run_process<P: AcpAgentPolicy>(
    protocol: AcpProtocol,
    policy: &Arc<Mutex<P>>,
    run: &mut Run<'_>,
    executable: &CliExecutable,
    log_path: &std::path::Path,
) -> Result<Driven, String> {
    let program = policy.lock().expect("ACP policy").label().program;
    let plan = policy.lock().expect("ACP policy").spawn_plan()?;
    let log = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .await
        .map_err(|source| format!("{program}: could not open log file: {source}"))?
        .into_std()
        .await;
    // The log can hold earlier turns' processes; what this one says starts
    // here.
    let said_from = log.metadata().map_or(0, |log| log.len());
    let (mut child, stdin, stdout) = spawn_agent(
        program,
        executable,
        plan,
        log.into(),
        run.request.overrides.before_spawn.as_ref(),
        &run.request.environment,
    )?;
    let (outcome, exit) = {
        let driver = drive(
            protocol,
            child_transport(stdin, stdout, program),
            policy,
            run,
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
    let source = match outcome {
        Ok(driven) => return Ok(driven),
        Err(source) => source,
    };
    // Whether or not its exit was seen before the pipe it closed.
    let said = read_log_from(log_path, said_from).await;
    let explained = policy.lock().expect("ACP policy").explain_exit(&said);
    if let Some(explained) = explained {
        return Err(explained);
    }
    let source = match exit {
        Some(Ok(status)) => format!("{source} ({program} exited: {status})"),
        Some(Err(wait)) => format!("{source} ({program} wait failed: {wait})"),
        None => source,
    };
    let tail = read_log_tail(log_path).await;
    Err(if tail.is_empty() {
        source
    } else {
        format!("{source}: {tail}")
    })
}

/// What each agent process of a run works from and writes to.
struct Run<'a> {
    request: &'a mut AcpSessionRequest,
    prompt: &'a mut SentPrompt,
    renderer: &'a mut EventRenderer,
    sink: &'a mut StatusSink,
    /// The agent's executable, in the process's adapter cache; `None` for
    /// a test's channel.
    adapter: Option<Adapter<'a>>,
}

/// What the run does once an agent process on `protocol` came to
/// `driven`: settle, or start another on the protocol it continues with. An
/// agent that answers v1 to v2 runs again, in a new process, on v1, unless
/// the run was cancelled meanwhile; the run says so, since it then runs
/// without what v2 adds. Nothing continues from v1, so a run starts at most
/// two processes.
fn after_process(
    protocol: AcpProtocol,
    driven: Driven,
    run: &mut Run<'_>,
) -> ControlFlow<Result<DriverOutcome, String>, AcpProtocol> {
    match (driven, protocol) {
        (Driven::Ran(outcome), _) => ControlFlow::Break(Ok(outcome)),
        (Driven::AgentSpeaksV1, AcpProtocol::V2) if run.request.cancellation.is_cancelled() => {
            ControlFlow::Break(Ok(stopped()))
        }
        (Driven::AgentSpeaksV1, AcpProtocol::V2) => {
            on_v1_notice(run);
            ControlFlow::Continue(AcpProtocol::V1)
        }
        (Driven::AgentSpeaksV1, AcpProtocol::V1) => {
            ControlFlow::Break(Err("acp: the agent answered v1 to v1".into()))
        }
    }
}

/// Says the run goes on v1, without what v2 adds.
fn on_v1_notice(run: &mut Run<'_>) {
    driver::render(
        run.renderer,
        run.sink,
        AgentEvent::Notice(
            "acp: the agent speaks ACP v1 only, so rho runs it on v1; a newer version of it may speak v2"
                .into(),
        ),
    );
}

/// The protocol a run starts on, its policy asking `asked`: v1 for an
/// agent its adapter cache knows to answer v1 to v2, so the run starts one
/// process, and says so as a fallback would.
fn start_on(asked: AcpProtocol, run: &mut Run<'_>) -> AcpProtocol {
    let protocol = run.adapter.map_or(asked, |adapter| adapter.start_on(asked));
    if protocol != asked {
        on_v1_notice(run);
    }
    protocol
}

/// Runs one connection to an agent process on `protocol`.
async fn drive<P: AcpAgentPolicy>(
    protocol: AcpProtocol,
    transport: impl agent_client_protocol::ConnectTo<agent_client_protocol::Client> + 'static,
    policy: &Arc<Mutex<P>>,
    run: &mut Run<'_>,
) -> Result<Driven, String> {
    let Run {
        request,
        prompt,
        renderer,
        sink,
        adapter,
    } = run;
    let tools = request.overrides.agent_tools.clone();
    let policy = Arc::clone(policy);
    let context = driver::DriverContext {
        prompt: &prompt.prompt,
        cwd: &request.cwd,
        resume: request.overrides.resume.as_deref(),
        added_dirs: &request.overrides.added_dirs,
        cancellation: &request.cancellation,
        inbox: &mut request.parent_messages,
        renderer,
        sink,
        person: request.overrides.person.as_ref(),
        prompt_results: &mut prompt.carried,
        after_compaction: request.overrides.after_compaction.as_mut(),
        background_work: request.overrides.background_work,
        runtime_children: request.overrides.runtime_children.clone(),
        adapter: *adapter,
        runtime_options: &request.overrides.runtime_options,
    };
    match protocol {
        AcpProtocol::V1 => driver::run(transport, policy, context, tools)
            .await
            .map(Driven::Ran),
        AcpProtocol::V2 => v2::run(transport, policy, context, tools).await,
    }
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
        (
            TurnClassification::Failure { .. }
            | TurnClassification::AgentFailed { .. }
            | TurnClassification::SignedOut { .. }
            | TurnClassification::Invalid,
            detail,
        ) => {
            let detail = detail.expect("a failed turn has a detail");
            sink.fail_turn(&terminal, detail).await;
        }
    }
}

/// Same artifact boundary as production, replacing only the physical
/// transport: each agent process is a channel `connect` opens. `adapter`,
/// when set, is the agent's entry in an adapter cache, as an executable's.
#[cfg(test)]
pub(super) async fn run_on_channels<P: AcpAgentPolicy>(
    mut request: AcpSessionRequest,
    mut policy: P,
    adapter: Option<Adapter<'_>>,
    mut connect: impl FnMut() -> agent_client_protocol::Channel,
) -> anyhow::Result<()> {
    let writer = super::test_support::watch_writer(&mut request);
    let mut sink = open_sink(&mut request, &policy)?;
    let mut renderer = EventRenderer::new(request.cwd.clone());
    let outcome = match prepare(&request, &mut policy) {
        Ok(()) => {
            let mut prompt = sent_prompt(&mut request);
            let asked = policy.protocol();
            let sign_in = policy.sign_in();
            let policy = Arc::new(Mutex::new(policy));
            let mut run = Run {
                request: &mut request,
                prompt: &mut prompt,
                renderer: &mut renderer,
                sink: &mut sink,
                adapter,
            };
            let mut protocol = start_on(asked, &mut run);
            let outcome = loop {
                let driven = match drive(protocol, connect(), &policy, &mut run).await {
                    Ok(driven) => driven,
                    Err(error) => break Err(error),
                };
                match after_process(protocol, driven, &mut run) {
                    ControlFlow::Break(outcome) => break outcome,
                    ControlFlow::Continue(next) => protocol = next,
                }
            };
            match sign_in {
                Some(sign_in) => {
                    say_signed_out(
                        outcome,
                        sign_in,
                        /*executable*/ None,
                        &request.cwd,
                        &request.environment,
                        &request.cancellation,
                        &mut sink,
                    )
                    .await
                }
                None => outcome,
            }
        }
        Err(error) => Err(error),
    };
    run_ended(&mut renderer, &mut sink);
    if let Some(inbox) = request.parent_messages.as_ref() {
        inbox.seal();
    }
    settle(sink, outcome).await;
    crate::run_artifacts::test_support::wait_for_writer(writer).await;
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
    run_on_channels(request, policy, None, move || {
        channel.take().expect("a one-process agent connects once")
    })
    .await
}
