//! Nested ToolHost execution with inherited authorization and parent event relay.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, OnceLock,
    },
    time::Instant,
};

use futures_util::future::join_all;
use rho_sdk::model::ImageContent;
use rho_sdk::tool::{
    ToolContext, ToolError, ToolErrorKind, ToolMetadata, ToolOutput, ToolProgress,
};
use rho_sdk::{Error as SdkError, ToolHost, ToolHostCall, ToolHostEvent, ToolHostRun};
use serde_json::Value;
use thiserror::Error;

use super::call_log::{NestedCallRecord, NestedCallStatus, Unsaid};
use super::exposure::{CodeModeSurface, ScriptTool, ToolCatalogEntry};
use super::search::search_entries;
use super::shown::{Shown, ShownSurfaces};
use super::unknown_tool::UnknownTool;
use crate::tools::{mcp::exported_name::resolve_foreign_spelling, ui::ReportedSurface};

pub(crate) const CODEMODE_TOOL_NAME: &str = "codemode";
/// Existing runaway-loop tripwire; failures name the limit and requested count.
const MAX_NESTED_CALLS: usize = 64;

/// Why a nested call has no result: `call_tool` stops the script with it, and
/// `call_tools` returns it in the call's place. A failure the tool reports is
/// a failed [`ToolOutput`] instead ([`reported_failure`]).
#[derive(Debug, Error)]
pub(super) enum BridgeError {
    #[error("codemode: parent call cancelled")]
    Cancelled,
    #[error("codemode: nested call budget exceeded (limit {max}, requested {requested})")]
    CallLimit { max: usize, requested: usize },
    /// Not a `source`: a raised script error prints its source chain, which
    /// would repeat the hint.
    #[error("codemode: {0}")]
    UnknownTool(UnknownTool),
    #[error("codemode: ToolHost error: {0}")]
    Host(#[from] SdkError),
}

/// Every nested call uses a child host inheriting policy, approvals, hooks and
/// run identity. The evaluator lives on a blocking thread, so awaited progress
/// cannot starve the parent task which drains events and answers host questions.
pub(super) struct ToolHostBridge {
    host: ToolHost,
    parent: ToolContext,
    /// Handles freeze with the child host, while contracts remain live until
    /// the first list/search/describe operation in this script.
    tools: Vec<ScriptTool>,
    catalog: OnceLock<Vec<ToolCatalogEntry>>,
    calls: AtomicUsize,
    /// Held while a rendered snapshot is sent, so concurrent calls cannot
    /// deliver an older snapshot after a newer one.
    log: tokio::sync::Mutex<CallLog>,
    /// Beside the log, whose lock is held while a report waits to be read:
    /// a cancelled call has to end at once.
    surfaces: std::sync::Mutex<ShownSurfaces>,
}

/// The script's nested calls: one row each in codemode's progress, and
/// what they show besides text, which codemode shows as its own.
#[derive(Default)]
struct CallLog {
    records: Vec<NestedCallRecord>,
    shown: Shown,
}

impl ToolHostBridge {
    pub(super) fn new(
        surface: Arc<CodeModeSurface>,
        parent: ToolContext,
    ) -> Result<Self, rho_sdk::tool::ToolError> {
        let (host, tools) = surface.snapshot(&parent)?;
        Ok(Self {
            host,
            parent,
            tools,
            catalog: OnceLock::new(),
            calls: AtomicUsize::new(0),
            log: tokio::sync::Mutex::default(),
            surfaces: std::sync::Mutex::default(),
        })
    }

    pub(super) fn search(&self, query: &str, limit: usize) -> Vec<&ToolCatalogEntry> {
        search_entries(self.catalog(), query, limit)
    }

    pub(super) fn describe(&self, name: &str) -> Option<&ToolCatalogEntry> {
        let name = self.resolve(name);
        let catalog = self.catalog();
        catalog
            .binary_search_by(|entry| entry.name.as_str().cmp(name))
            .ok()
            .map(|index| &catalog[index])
    }

    /// The registered name a script means. Another harness's MCP spelling, such
    /// as T3 Code's `mcp__t3_code__<tool>`, resolves when it names exactly one
    /// tool; anything else, including an exact name, passes through unchanged.
    /// Nested hosts, hooks, and approvals only ever see the registered name.
    /// This is the only name-shaped policy that changes which tool runs, and
    /// the MCP module owns it; [`UnknownTool`] only suggests a name.
    fn resolve<'a>(&'a self, name: &'a str) -> &'a str {
        resolve_foreign_spelling(name, self.tools.iter().map(ScriptTool::name)).unwrap_or(name)
    }

    fn catalog(&self) -> &[ToolCatalogEntry] {
        self.catalog.get_or_init(|| {
            let mut entries: Vec<_> = self.tools.iter().map(ScriptTool::catalog_entry).collect();
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            entries
        })
    }

    /// The evaluator and native tool waits share the parent cancellation token.
    pub(super) fn cancellation(&self) -> &rho_sdk::CancellationToken {
        self.parent.cancellation()
    }

    #[cfg(test)]
    pub(super) fn call_count(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    /// Nested calls that started; unlike `calls`, excludes budget rejections.
    pub(super) async fn started_calls(&self) -> usize {
        self.log.lock().await.records.len()
    }

    /// Which nested commands still run, and which calls failed and why.
    pub(super) async fn unsaid(&self) -> Unsaid {
        Unsaid::of(&self.log.lock().await.records)
    }

    /// What the script's nested calls showed besides text, for codemode's
    /// output: the latest presentation, and every image.
    pub(super) async fn take_shown(&self) -> (ToolMetadata, Vec<ImageContent>) {
        let shown = std::mem::take(&mut self.log.lock().await.shown);
        (shown.metadata(), shown.into_images())
    }

    /// How the script's call ends once it is cancelled.
    pub(super) fn cancelled(&self) -> ToolError {
        self.surfaces().cancelled()
    }

    fn surfaces(&self) -> std::sync::MutexGuard<'_, ShownSurfaces> {
        self.surfaces.lock().expect("script surfaces")
    }

    pub(super) async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<ToolOutput, BridgeError> {
        self.reserve(1)?;
        self.run_call(name.to_owned(), arguments).await
    }

    /// Runs independent calls concurrently and returns their results in input
    /// order. The whole batch is checked against the call budget before any
    /// call starts, and a cancelled parent fails the batch.
    ///
    /// Every call starts at once, so all of them prepare and await approval
    /// together, as a model-issued batch does. The child host bounds how many
    /// execute at once.
    pub(super) async fn call_tools(
        &self,
        calls: Vec<(String, Value)>,
    ) -> Result<Vec<Result<ToolOutput, BridgeError>>, BridgeError> {
        self.reserve(calls.len())?;
        let results = join_all(
            calls
                .into_iter()
                .map(|(name, arguments)| self.run_call(name, arguments)),
        )
        .await;
        if self.parent.cancellation().is_cancelled() {
            return Err(BridgeError::Cancelled);
        }
        Ok(results)
    }

    fn reserve(&self, count: usize) -> Result<(), BridgeError> {
        if self.parent.cancellation().is_cancelled() {
            return Err(BridgeError::Cancelled);
        }
        let requested = self.calls.fetch_add(count, Ordering::Relaxed) + count;
        if requested > MAX_NESTED_CALLS {
            return Err(BridgeError::CallLimit {
                max: MAX_NESTED_CALLS,
                requested,
            });
        }
        Ok(())
    }

    async fn run_call(&self, name: String, arguments: Value) -> Result<ToolOutput, BridgeError> {
        if self.parent.cancellation().is_cancelled() {
            return Err(BridgeError::Cancelled);
        }
        let name = self.resolve(&name).to_owned();
        let started = Instant::now();
        let is_shell = matches!(name.as_str(), "bash" | "powershell");
        let record = NestedCallRecord::running(&name, &arguments);
        let index = {
            let mut log = self.log.lock().await;
            log.records.push(record);
            log.records.len() - 1
        };
        // The child host holds exactly the script tools, so a call to
        // `codemode` or `tool_search` fails here as a self-call, and another
        // unknown name with what the model likely meant, instead of the
        // host's bare refusal.
        let result: Result<ToolOutput, BridgeError> = async {
            UnknownTool::check(&name, self.tools.iter().map(ScriptTool::name))
                .map_err(BridgeError::UnknownTool)?;
            if name == crate::tools::ui::TOOL_NAME {
                if let Some(refused) = self.surfaces().refused() {
                    return Ok(ToolOutput::text(refused).failed());
                }
            }
            let run = self.host.start(ToolHostCall::new(name, arguments))?;
            self.report(index, /*presents*/ None, |_, _| {}).await;
            Ok(self.run_nested(run, index).await?)
        }
        .await;
        let still_running = is_shell && result.as_ref().is_ok_and(rho_tools::is_still_running);
        let cancelled = self.parent.cancellation().is_cancelled();
        let presents = result.as_ref().ok().map(ToolOutput::presentation);
        self.report(index, presents, |record, shown| {
            if let Ok(output) = &result {
                shown.add_images(output.images());
            }
            record.duration_ms = Some(started.elapsed().as_millis() as u64);
            match &result {
                Ok(output) if still_running => {
                    record.set_still_running(output.content());
                }
                Ok(output) if !output.is_failure() => {
                    record.status = NestedCallStatus::Ok;
                    record.detail = None;
                }
                Ok(output) => {
                    record.status = NestedCallStatus::Error;
                    record.set_error(output.content());
                }
                Err(_) if cancelled => record.status = NestedCallStatus::Cancelled,
                Err(BridgeError::Host(SdkError::Cancelled)) => {
                    record.status = NestedCallStatus::Cancelled;
                }
                Err(error) => {
                    record.status = NestedCallStatus::Error;
                    record.set_error(&error.to_string());
                }
            }
        })
        .await;
        if still_running {
            // No script is to take it for a finished command.
            return result.map(ToolOutput::failed);
        }
        result
    }

    /// Updates one call's record and what the calls show, now also what the
    /// call `presents`, then relays every row as the parent's progress text.
    /// Each progress replaces the last, so it repeats the latest
    /// presentation, but a surface goes out once, with the report of the
    /// call that showed it: clients get it as a call of its own.
    async fn report(
        &self,
        index: usize,
        presents: Option<&ToolMetadata>,
        update: impl FnOnce(&mut NestedCallRecord, &mut Shown),
    ) {
        let mut log = self.log.lock().await;
        let CallLog { records, shown } = &mut *log;
        update(&mut records[index], shown);
        let mut metadata = shown.metadata();
        if let Some(presents) = presents {
            if let Some(surface) = ReportedSurface::of(presents) {
                self.surfaces().present(&surface.shown);
                let report = presents.assets().iter().cloned();
                metadata = report.fold(metadata, ToolMetadata::asset);
            } else {
                shown.present(presents);
                metadata = shown.metadata();
            }
        }
        let rendered = records
            .iter()
            .map(NestedCallRecord::row)
            .collect::<Vec<_>>()
            .join("\n");
        let _ = self
            .parent
            .progress()
            .send(ToolProgress::new(rendered).with_metadata(metadata))
            .await;
    }

    /// Runs a started call to its result. An error the tool reports is a
    /// failed output, unless a person cancelled the call or refused a question
    /// it asked: then it stays an error, which stops the script. An approver
    /// that ends the run, as Auto's classifier does at its limit, cancels only
    /// the call's own token, so that is passed on to the parent.
    async fn run_nested(&self, mut run: ToolHostRun, index: usize) -> Result<ToolOutput, SdkError> {
        let cancellation = self.parent.cancellation().clone();
        let mut refused = false;
        loop {
            tokio::select! {
                biased;
                () = cancellation.cancelled() => {
                    run.cancel();
                    return run.outcome().await;
                }
                event = run.next_event() => match event {
                    Some(ToolHostEvent::Progress(progress)) => {
                        self.report(index, Some(progress.metadata()), |record, _| {
                            record.set_progress(progress.message());
                        })
                        .await;
                    }
                    Some(ToolHostEvent::HostInputRequested(mut pending)) => {
                        match self.parent.request_host_input(pending.request().clone()).await {
                            Ok(response) => {
                                let _ = pending.respond(response);
                            }
                            Err(SdkError::HostInputRefused { refusal }) => {
                                refused = true;
                                let _ = pending.refuse(refusal);
                            }
                            // Dropping the question fails it for the tool.
                            Err(_) => {}
                        }
                    }
                    Some(_) => {}
                    None => {
                        if run.cancellation_handle().is_cancelled() {
                            cancellation.cancel();
                        }
                        return match run.outcome().await {
                            Err(SdkError::Tool(error)) if !refused => reported_failure(error),
                            outcome => outcome,
                        };
                    }
                },
            }
        }
    }
}

/// A failure the tool itself reports, as the failed output a direct call shows
/// the model. Denial, cancellation and any kind a newer SDK adds stay errors.
fn reported_failure(error: ToolError) -> Result<ToolOutput, SdkError> {
    match error.kind() {
        // Tools also report `InvalidArguments` for state that changes under a
        // script, such as a browser tab that closed.
        ToolErrorKind::Execution | ToolErrorKind::InvalidArguments => {
            Ok(ToolOutput::text(error.message()).failed())
        }
        _ => Err(SdkError::Tool(error)),
    }
}

#[cfg(test)]
#[path = "bridge_shown_tests.rs"]
mod shown_tests;
