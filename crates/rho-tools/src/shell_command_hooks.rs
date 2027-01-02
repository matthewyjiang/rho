//! Host preparation and model-only notes for a shell call.

use std::{future::Future, path::PathBuf, pin::Pin};

use rho_sdk::{CancellationToken, ProcessEnvironment};

use crate::long_text::{streams_within, LongText};

/// Work a host does while preparing or reporting a command.
pub type CommandFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Prepares a shell command before approval. Return the exact text to authorize
/// and run, with a callback for this call's result.
pub trait CommandHooks: Send + Sync {
    fn before(&self, input: CommandInput) -> CommandFuture<'_, CommandPlan>;
}

/// The requested command and the environment it will run in.
#[non_exhaustive]
pub struct CommandInput {
    pub text: String,
    /// Check the command without rewriting or annotating it.
    pub guard_only: bool,
    pub cwd: PathBuf,
    pub environment: ProcessEnvironment,
    pub cancellation: CancellationToken,
}

impl CommandInput {
    pub fn new(
        text: String,
        cwd: PathBuf,
        environment: ProcessEnvironment,
        cancellation: CancellationToken,
    ) -> Self {
        Self {
            text,
            guard_only: false,
            cwd,
            environment,
            cancellation,
        }
    }
}

/// A command to authorize and its per-call result handler.
pub struct CommandPlan {
    pub(crate) text: String,
    pub restriction: Option<rho_sdk::CommandRestriction>,
    pub(crate) after: Box<dyn AfterCommand>,
}

impl CommandPlan {
    pub fn new(text: String, after: Box<dyn AfterCommand>) -> Self {
        Self {
            text,
            after,
            restriction: None,
        }
    }
}

/// Returns one model-only note per line. Called once on exit, timeout or
/// handover, not on denial or cancellation. A handed-over command carries
/// the same notes to its eventual completion.
pub trait AfterCommand: Send + Sync {
    fn after(&self, result: CommandResult) -> CommandFuture<'_, Vec<String>>;

    /// Host-facing diagnostics for this call, separate from the model text.
    fn notices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// The result available when the shell tool returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommandResult {
    /// Bytes of result text before notes, or retained output so far at handover.
    pub output_bytes: usize,
    /// The command failed or timed out.
    pub failed: bool,
    /// The command exited, rather than timing out or going to the host.
    pub finished: bool,
}

impl CommandResult {
    pub fn exited(output_bytes: usize, failed: bool) -> Self {
        Self {
            output_bytes,
            failed,
            finished: true,
        }
    }
    pub fn timed_out(output_bytes: usize) -> Self {
        Self {
            output_bytes,
            failed: true,
            finished: false,
        }
    }
    pub fn handed_over(output_bytes: usize) -> Self {
        Self {
            output_bytes,
            failed: false,
            finished: false,
        }
    }
}

/// Handover and the ordinary result path race the same deadline. A timeout
/// while handing over must not start the callback again.
pub(crate) struct Completion {
    pub callback: Box<dyn AfterCommand>,
    started: std::sync::OnceLock<()>,
}

impl Completion {
    pub fn new(callback: Box<dyn AfterCommand>) -> Self {
        Self {
            callback,
            started: std::sync::OnceLock::new(),
        }
    }
}

/// Frame each note as a line distinct from the shell's labeled output.
pub(crate) async fn notes(after: &Completion, result: CommandResult, max: usize) -> Option<String> {
    after.started.set(()).ok()?;
    let mut notes = String::new();
    for line in after.callback.after(result).await {
        let line = line.trim();
        if line.is_empty() || line.len() >= max.saturating_sub(notes.len()) {
            continue;
        }
        let line = line.replace(['\r', '\n'], " ");
        let line = if line.starts_with('[') && line.ends_with(']') {
            line
        } else {
            format!("[{line}]")
        };
        if line.len() + 1 > max.saturating_sub(notes.len()) {
            continue;
        }
        if !notes.is_empty() {
            notes.push('\n');
        }
        notes.push_str(&line);
    }
    (!notes.is_empty()).then_some(notes)
}

pub(crate) fn without_notes(mut text: &str) -> &str {
    while let Some((line, rest)) = text.split_once('\n') {
        if !line.starts_with('[') || !line.ends_with(']') {
            break;
        }
        text = rest;
    }
    text
}

/// Give notes space in the model text only. Never trade the command's
/// status (including the process id at handover) for a note.
pub(crate) fn on_top(notes: Option<String>, text: String, max: usize) -> String {
    let Some(notes) = notes else { return text };
    let room = max.saturating_sub(notes.len() + 1);
    if text.len() <= room {
        return format!("{notes}\n{text}");
    }
    let content = crate::rendered::without_dropped_data_note(&text);
    let (body, footer) = if content.starts_with(crate::shell_process::TIMED_OUT) {
        let Some((_, body)) = content.split_once("\n\n") else {
            return text;
        };
        (body, "")
    } else {
        let Some((body, _)) = content.rsplit_once("\n\n") else {
            return text;
        };
        (body, &content[body.len()..])
    };
    let Some((_, streams)) = body.split_once('\n') else {
        return text;
    };
    let header = &text[..text.len() - streams.len() - footer.len()];
    let (first, separator, second) = match streams.rsplit_once("\n\nstderr:\n") {
        Some((out, err)) => (out, "\n\nstderr:\n", err),
        None => (streams, "", ""),
    };
    let Some(budget) = room.checked_sub(header.len() + separator.len() + footer.len()) else {
        return text;
    };
    let (first, second) = streams_within(
        &LongText::whole(first),
        &LongText::whole(second),
        budget,
        |bytes| format!("[{bytes} bytes left out here]"),
    );
    if first.len() + second.len() > budget {
        return text;
    }
    format!("{notes}\n{header}{first}{separator}{second}{footer}")
}
