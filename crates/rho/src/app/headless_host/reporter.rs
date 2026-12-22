//! The `--output-file` status contract of a headless run: `rho run
//! --output-file` and every delegated child keep a status file and event log
//! a parent watches, and `rho run` streams progress to stdout so a watching
//! pane shows live activity.

use std::{
    io::{self, Write},
    path::PathBuf,
};

use crate::{
    app::{agent_concurrency::SlotWait, retry_wait, subagent_messaging::SteeringSlot},
    run_artifacts::RunArtifactIdentity,
    subagent::RunState,
};

/// Keeps one run's status file and event log as its events arrive.
pub(crate) struct RunReporter {
    sink: crate::run_artifacts::RunArtifactSink,
    adapter: crate::tui::event_adapter::SdkEventAdapter,
    stream_output: bool,
    /// A delegated child's parent messages, which the status file records
    /// as each is applied.
    steering_slot: Option<SteeringSlot>,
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
        let sink = crate::run_artifacts::RunArtifactSink::open(
            path, &identity, prompt, /*status_tx*/ None,
        )?;
        Ok(Self {
            sink,
            // MCP tools connect with the session, after this reporter exists.
            adapter: crate::tui::event_adapter::SdkEventAdapter::new(
                cwd,
                crate::tools::mcp::exported_name::McpToolNames::default(),
            ),
            stream_output,
            steering_slot: None,
        })
    }

    /// Resume after the executor already wrote the Starting boundary, into
    /// `sink`, which [`crate::run_artifacts::RunArtifactSink::continue_from`]
    /// opened to publish each status to the parent and take the title the
    /// parent names the run with.
    pub(crate) fn continue_into(
        sink: crate::run_artifacts::RunArtifactSink,
        cwd: PathBuf,
        steering_slot: Option<SteeringSlot>,
    ) -> Self {
        Self {
            sink,
            adapter: crate::tui::event_adapter::SdkEventAdapter::new(
                cwd,
                crate::tools::mcp::exported_name::McpToolNames::default(),
            ),
            stream_output: false,
            steering_slot,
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
            .record_attachment(crate::run_artifacts::AttachmentEvent::Notice(text));
    }

    pub(super) fn on_event(&mut self, event: &rho_sdk::RunEvent) {
        use rho_sdk::RunEvent;

        if let rho_sdk::RunEvent::SteeringApplied { ids } = event {
            if let Some(slot) = &self.steering_slot {
                for message in slot.applied(ids) {
                    self.sink
                        .record_attachment(crate::run_artifacts::AttachmentEvent::Message(
                            Box::new(crate::presentation::parent_message_card(
                                message.into_string(),
                                rho_protocol::display::NotificationDelivery::Received,
                                "applied to conversation history".into(),
                            )),
                        ));
                }
            }
        }
        let attachments = crate::tui::translate_run_event(&mut self.adapter, event);
        for attachment in attachments {
            // Reasoning is deliberately kept out of `last_text`: the status file
            // carries the answer, not the thinking.
            if let crate::run_artifacts::AttachmentEvent::AssistantTextDelta(text) = &attachment {
                if !text.is_empty() {
                    self.sink.append_last_text(text);
                }
            }
            self.sink.record_attachment(attachment);
        }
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
                self.sink.status.last_activity =
                    Some(format!("waiting for questionnaire: {}", request.title()));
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

    #[cfg(test)]
    pub(crate) fn status(&self) -> &crate::subagent::RunStatus {
        &self.sink.status
    }

    pub(super) fn write(&mut self) {
        self.sink.publish();
    }

    /// Ends the status as `ok`, with the run's answer and usage.
    pub(crate) fn finish_ok(&mut self, outcome: &rho_sdk::RunOutcome) {
        let usage = outcome.usage();
        self.sink.status.input_tokens = usage.inclusive_prompt_tokens();
        self.sink.status.output_tokens = usage.output_tokens;
        self.sink.finish_ok(Some(outcome.text().to_string()));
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

#[cfg(test)]
#[path = "reporter_tests.rs"]
mod tests;
