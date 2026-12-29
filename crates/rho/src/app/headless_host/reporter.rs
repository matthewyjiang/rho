//! The `--output-file` status contract of a headless run: `rho run
//! --output-file` and every delegated child keep a status file and event log
//! a parent watches, and `rho run` streams progress to stdout so a watching
//! pane shows live activity.

use std::{
    collections::HashMap,
    io::{self, Write},
    path::PathBuf,
};

use rho_sdk::{tool::ToolProgress, HostInputId, ToolCallId};

use super::{
    event_adapter::SdkEventAdapter,
    sdk_writer::{translate_run_event, translate_running_call, CallWaits},
};
use crate::app::{agent_concurrency::SlotWait, retry_wait, subagent_messaging::SteeringSlot};
use rho_other_agents::{run_artifacts::RunArtifactIdentity, subagent::RunState};

/// Keeps one run's status file and event log as its events arrive.
pub(crate) struct RunReporter {
    sink: rho_other_agents::run_artifacts::RunArtifactSink,
    adapter: SdkEventAdapter,
    stream_output: bool,
    /// A delegated child's parent messages, which the status file records
    /// as each is applied.
    steering_slot: Option<SteeringSlot>,
    /// The questions still open, in the order they were asked.
    questions: Vec<OpenQuestion>,
    /// The last progress of each running call that reported any, which its
    /// card keeps while a question of it opens and closes.
    progress: HashMap<ToolCallId, ToolProgress>,
}

/// A question a call asked that nobody has answered yet.
struct OpenQuestion {
    id: HostInputId,
    call_id: ToolCallId,
    title: String,
}

impl RunReporter {
    /// Starts `rho run --output-file`'s status file at `path`, which no
    /// parent in this process watches.
    pub(crate) fn new(
        path: PathBuf,
        identity: RunArtifactIdentity,
        cwd: PathBuf,
        prompt: &str,
        stream_output: bool,
    ) -> anyhow::Result<Self> {
        let sink = rho_other_agents::run_artifacts::RunArtifactSink::open(
            path, &identity, prompt, /*status_tx*/ None,
        )?;
        Ok(Self {
            sink,
            // MCP tools connect with the session, after this reporter exists.
            adapter: SdkEventAdapter::new(
                cwd,
                crate::tools::mcp::exported_name::McpToolNames::default(),
            ),
            stream_output,
            steering_slot: None,
            questions: Vec::new(),
            progress: HashMap::new(),
        })
    }

    /// Resume after the executor already wrote the Starting boundary, into
    /// `sink`, which [`rho_other_agents::run_artifacts::RunArtifactSink::continue_from`]
    /// opened to publish each status to the parent and take the title the
    /// parent names the run with.
    pub(crate) fn continue_into(
        sink: rho_other_agents::run_artifacts::RunArtifactSink,
        cwd: PathBuf,
        steering_slot: Option<SteeringSlot>,
    ) -> Self {
        Self {
            sink,
            adapter: SdkEventAdapter::new(
                cwd,
                crate::tools::mcp::exported_name::McpToolNames::default(),
            ),
            stream_output: false,
            steering_slot,
            questions: Vec::new(),
            progress: HashMap::new(),
        }
    }

    /// Shows the run `queued` while it waits in line for the slot it gave
    /// back (see `agent_concurrency::RunSlot`), and running once it has one.
    pub(super) fn show_slot_wait(&mut self, wait: SlotWait) {
        match wait {
            SlotWait::InLine => self.sink.mark_queued(),
            SlotWait::NotWaiting => self.sink.mark_running("running"),
        }
    }

    /// Identify the session's MCP calls on progress cards once they connect.
    pub(super) fn set_mcp_tools(
        &mut self,
        mcp_tools: crate::tools::mcp::exported_name::McpToolNames,
    ) {
        self.adapter.set_mcp_tools(mcp_tools);
    }

    /// Keeps `text`, a notice of the session's, for whoever attaches.
    pub(super) fn notice(&mut self, text: String) {
        self.sink
            .record_attachment(rho_other_agents::run_artifacts::AttachmentEvent::Notice(
                text,
            ));
    }

    pub(super) fn on_event(&mut self, event: &rho_sdk::RunEvent) {
        use rho_sdk::RunEvent;

        if let rho_sdk::RunEvent::SteeringApplied { ids } = event {
            if let Some(slot) = &self.steering_slot {
                for message in slot.applied(ids) {
                    self.sink.record_attachment(
                        rho_other_agents::run_artifacts::AttachmentEvent::Message(Box::new(
                            rho_other_agents::presentation::parent_message_card(
                                message.into_string(),
                                rho_protocol::display::NotificationDelivery::Received,
                                "applied to conversation history".into(),
                            ),
                        )),
                    );
                }
            }
        }
        match event {
            RunEvent::ToolHostInputRequested { call_id, request } => {
                self.questions.push(OpenQuestion {
                    id: request.id().clone(),
                    call_id: call_id.clone(),
                    title: request.title().to_owned(),
                });
                self.record_running_call(call_id);
            }
            RunEvent::ToolUpdated { call_id, progress } => {
                self.progress.insert(call_id.clone(), progress.clone());
                self.record_running_call(call_id);
            }
            RunEvent::ToolFinished { call_id, .. } => {
                self.record_translated(event);
                self.progress.remove(call_id);
                // A call can end with its question open, as a cancelled one.
                let open = self.questions.len();
                self.questions
                    .retain(|question| question.call_id != *call_id);
                if self.questions.len() != open {
                    self.show_question_closed();
                }
            }
            _ => self.record_translated(event),
        }
        self.show_status(event);
    }

    /// Keeps the card of the running call `call_id` for whoever attaches,
    /// with its last progress and whether a question of it is open.
    fn record_running_call(&mut self, call_id: &ToolCallId) {
        let asks = self.questions.iter().any(|open| open.call_id == *call_id);
        let progress = self.progress.get(call_id).cloned();
        let attachments = translate_running_call(
            &mut self.adapter,
            call_id.clone(),
            progress.unwrap_or_else(|| ToolProgress::new("")),
            if asks {
                CallWaits::ForAnswer
            } else {
                CallWaits::No
            },
        );
        for attachment in attachments {
            self.sink.record_attachment(attachment);
        }
    }

    fn record_translated(&mut self, event: &rho_sdk::RunEvent) {
        for attachment in translate_run_event(&mut self.adapter, event) {
            // Reasoning is deliberately kept out of `last_text`: the status file
            // carries the answer, not the thinking.
            if let rho_other_agents::run_artifacts::AttachmentEvent::AssistantTextDelta(text) =
                &attachment
            {
                if !text.is_empty() {
                    self.sink.append_last_text(text);
                }
            }
            self.sink.record_attachment(attachment);
        }
    }

    fn show_status(&mut self, event: &rho_sdk::RunEvent) {
        use rho_sdk::RunEvent;

        match event {
            RunEvent::StepStarted { step, .. } => {
                // The step starts before its request waits for a slot, but
                // the wait can reach the reporter first: a run shown back in
                // line stays so. A reporter starts at `starting`, so
                // `queued` only ever means back in line.
                if self.sink.status.state != RunState::Queued {
                    self.sink.status.state = RunState::Running;
                }
                self.sink.status.turns = *step as u64;
                self.sink.publish();
            }
            RunEvent::ToolStarted { name, .. } => {
                self.sink.status.last_activity = Some(format!("tool: {name}"));
                self.stream(&format!("\n[tool] {name}\n"));
                self.sink.publish();
            }
            RunEvent::HostInputRequested { request }
            | RunEvent::ToolHostInputRequested { request, .. } => {
                self.sink.status.last_activity = Some(waiting_for(request.title()));
                self.sink.publish();
            }
            RunEvent::AssistantTextDelta { text } => {
                self.sink.status.last_activity = Some("assistant text".into());
                self.stream(text);
                // Attachment path already published throttled when translated.
            }
            // Published throttled with its attachment, as reply text is.
            RunEvent::ReasoningDelta { .. } | RunEvent::ReasoningSummaryDelta { .. } => {
                self.sink.status.last_activity = Some("reasoning".into());
            }
            RunEvent::ProviderRetryScheduled {
                retry,
                max_retries,
                wait,
            } => {
                if let Some(text) = retry_wait::long_wait_notice(event) {
                    self.notice(text);
                }
                self.sink.status.last_activity =
                    Some(retry_wait::waiting(*retry, *max_retries, *wait));
                self.sink.publish();
            }
            RunEvent::ProviderStreamReset { reason, .. } => {
                // A failure's `ProviderRetryScheduled` just said what the
                // run waits for.
                if !matches!(
                    reason,
                    rho_sdk::ProviderStreamResetReason::RetryableFailure { .. }
                ) {
                    self.sink.status.last_activity = Some("retrying provider response".into());
                }
                self.sink.status.last_text = None;
                self.stream("\n[provider response discarded; retrying]\n");
                self.sink.publish();
            }
            RunEvent::UsageUpdated { usage } => {
                self.sink.status.input_tokens = usage.inclusive_prompt_tokens();
                self.sink.status.output_tokens = usage.output_tokens;
            }
            _ => {}
        }
    }

    /// Question `id` was answered or refused: the call that asked goes on,
    /// and neither its card nor the status says it waits for that answer.
    pub(super) fn question_closed(&mut self, id: &HostInputId) {
        let Some(at) = self.questions.iter().position(|open| open.id == *id) else {
            return;
        };
        let closed = self.questions.remove(at);
        self.record_running_call(&closed.call_id);
        self.show_question_closed();
    }

    /// Says what the run does once a question closed: it waits for the last
    /// one still open, or goes on. A run shown back in line for its slot
    /// stays so.
    fn show_question_closed(&mut self) {
        if self.sink.status.state == RunState::Queued {
            return;
        }
        self.sink.status.last_activity = Some(match self.questions.last() {
            Some(open) => waiting_for(&open.title),
            None => "running".into(),
        });
        self.sink.publish();
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> &rho_other_agents::subagent::RunStatus {
        &self.sink.status
    }

    pub(super) fn write(&mut self) {
        self.sink.publish();
    }

    /// Ends the status with the run's usage: as `ok` with its answer, or as
    /// failed when a content filter stopped it. `error` says when the answer
    /// was cut off, not the answer, which a reader may parse.
    pub(crate) fn finish_ok(&mut self, outcome: &rho_sdk::RunOutcome) {
        let usage = outcome.usage();
        self.sink.status.input_tokens = usage.inclusive_prompt_tokens();
        self.sink.status.output_tokens = usage.output_tokens;
        match outcome.stop_reason() {
            rho_sdk::StopReason::Refusal => {
                self.sink.set_result(outcome.text().to_owned());
                return self.sink.finish_error(crate::usage::CONTENT_FILTERED);
            }
            rho_sdk::StopReason::MaxTokens => {
                self.sink.status.error = Some(crate::app::automation::CUT_OFF.into());
            }
            _ => {}
        }
        self.sink.finish_ok(Some(outcome.text().to_owned()));
    }

    /// Ends the status as `ok` with `reply`, an answer the run's session
    /// already saved, so no model request reports usage.
    pub(crate) fn finish_answered(&mut self, reply: String) {
        self.sink.finish_ok(Some(reply));
    }

    /// Ends the status as stopped: by a stop, or at `rho run`'s step limit.
    pub(crate) fn finish_stopped(&mut self) {
        self.sink.finish_stopped("stopped");
    }

    pub(crate) fn finish_error(&mut self, error: &anyhow::Error) {
        self.sink.finish_error(format!("{error:#}"));
    }

    fn stream(&self, text: &str) {
        if !self.stream_output {
            return;
        }
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(text.as_bytes());
        let _ = stdout.flush();
    }
}

/// The activity of a run whose question titled `title` is open.
fn waiting_for(title: &str) -> String {
    format!("waiting for questionnaire: {title}")
}

#[cfg(test)]
#[path = "reporter_tests.rs"]
mod tests;
