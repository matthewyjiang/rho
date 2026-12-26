use super::inline_shell_config::{resolve_shell, ShellArgv};
use crate::{
    presentation::tool_output::{stream_lines, strip_escapes},
    process_tree::{ProcessTree, SupervisedTree},
};

use std::{collections::VecDeque, path::Path, process::Stdio};

use rho_protocol::display::{ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader};
use rho_sdk::TRUNCATION_MARKER;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::mpsc,
};

const INLINE_SHELL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineShellMode {
    IncludeInContext,
    ExcludeFromContext,
}

impl InlineShellMode {
    /// Parse a history or pasted entry that still uses the `!` / `!!` prefix form.
    pub(super) fn parse(input: &str) -> Option<(Self, &str)> {
        if let Some(command) = input.strip_prefix("!!") {
            Some((Self::ExcludeFromContext, command.trim()))
        } else {
            input
                .strip_prefix('!')
                .map(|command| (Self::IncludeInContext, command.trim()))
        }
    }

    pub(super) const fn included_in_context(self) -> bool {
        matches!(self, Self::IncludeInContext)
    }

    pub(super) const fn history_prefix(self) -> &'static str {
        match self {
            Self::IncludeInContext => "!",
            Self::ExcludeFromContext => "!!",
        }
    }
}

/// Compact top-divider labels for shell mode, longest first for width fitting.
pub(super) fn mode_divider_labels(mode: InlineShellMode) -> &'static [&'static str] {
    match mode {
        InlineShellMode::IncludeInContext => {
            &["shell · included in context", "shell · in context", "shell"]
        }
        InlineShellMode::ExcludeFromContext => &[
            "shell · excluded from context",
            "shell · not in context",
            "shell",
        ],
    }
}

pub(super) struct PendingShellTask {
    mode: InlineShellMode,
    max_output_bytes: usize,
    shell: String,
    command: String,
    stdout: String,
    stderr: String,
    updates: mpsc::UnboundedReceiver<ShellStreamUpdate>,
    handle: tokio::task::JoinHandle<std::io::Result<ShellOutput>>,
    /// Rendered card lines reused across frames. A running shell's output only
    /// grows, so buffer lengths plus theme generation are a complete content
    /// key; without this every animation frame re-cloned and re-wrapped the
    /// whole captured output.
    render_cache: Option<ShellRenderCache>,
}

impl PendingShellTask {
    #[cfg(test)]
    pub(super) fn test_task(stdout: impl Into<String>) -> Self {
        let (_tx, rx) = mpsc::unbounded_channel();
        Self {
            mode: InlineShellMode::IncludeInContext,
            max_output_bytes: crate::config::DEFAULT_MAX_OUTPUT_BYTES,
            shell: "sh".into(),
            command: "printf hello".into(),
            stdout: stdout.into(),
            stderr: String::new(),
            updates: rx,
            handle: tokio::spawn(std::future::pending()),
            render_cache: None,
        }
    }
}

/// Keyed render for one running shell's card.
struct ShellRenderCache {
    stdout_len: usize,
    stderr_len: usize,
    width: usize,
    max_tool_output_lines: usize,
    max_image_height: u16,
    theme_generation: u64,
    syntax_ready: bool,
    lines: Vec<ratatui::text::Line<'static>>,
}

#[derive(Clone, Copy)]
enum ShellStreamKind {
    Stdout,
    Stderr,
}

struct ShellStreamUpdate {
    kind: ShellStreamKind,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShellOutput {
    pub(super) shell: String,
    pub(super) command: String,
    stdout: CapturedStream,
    stderr: CapturedStream,
    pub(super) exit_code: String,
    pub(super) ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CapturedStream {
    display: String,
    // Only present on overflow. The card keeps its original prefix instead.
    tail: Option<String>,
}

impl From<String> for CapturedStream {
    fn from(display: String) -> Self {
        Self {
            display,
            tail: None,
        }
    }
}

#[cfg(test)]
pub(super) async fn execute(
    shell: &str,
    command: &str,
    cwd: &Path,
) -> std::io::Result<ShellOutput> {
    execute_streaming(
        shell,
        command,
        cwd,
        None,
        crate::config::DEFAULT_MAX_OUTPUT_BYTES,
    )
    .await
}

async fn execute_streaming(
    shell: &str,
    command: &str,
    cwd: &Path,
    updates: Option<mpsc::UnboundedSender<ShellStreamUpdate>>,
    max_output_bytes: usize,
) -> std::io::Result<ShellOutput> {
    let mut process = Command::new(shell);
    let plan = ShellArgv::for_shell(shell, command);
    process.args(&plan.args);
    if plan.carries_parent_path {
        if let Some(path) = rho_tools::parent_path_for(&rho_sdk::ProcessEnvironment::InheritAll) {
            process.env(rho_tools::PARENT_PATH_VAR, path);
        }
    }
    SupervisedTree::prepare(&mut process);
    let mut child = process
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut tree = match SupervisedTree::attach(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(error);
        }
    };
    let stdout = child.stdout.take().expect("stdout configured as piped");
    let stderr = child.stderr.take().expect("stderr configured as piped");
    // One shared deadline for the readers and the wait. A command that leaves a
    // background process holding the pipe never reaches EOF, so readers that only
    // waited on EOF would outlive the killed child and hang the task forever.
    let deadline = tokio::time::Instant::now() + INLINE_SHELL_TIMEOUT;
    let stdout_updates = updates.clone();
    let stdout_reader = read_stream(
        stdout,
        ShellStreamKind::Stdout,
        stdout_updates,
        deadline,
        max_output_bytes,
    );
    let stderr_reader = read_stream(
        stderr,
        ShellStreamKind::Stderr,
        updates,
        deadline,
        max_output_bytes,
    );
    let wait = async {
        match tokio::time::timeout_at(deadline, child.wait()).await {
            Ok(status) => {
                // Background descendants must not retain the output pipes after
                // the shell exits. The guard also covers task abortion.
                tree.kill();
                status
            }
            Err(_) => {
                tree.kill();
                // The job may already have terminated the child. A second kill
                // must not replace the timeout with an already-exited OS error.
                let _ = child.kill().await;
                let _ = child.wait().await;
                Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "inline shell command timed out after {} seconds",
                        INLINE_SHELL_TIMEOUT.as_secs()
                    ),
                ))
            }
        }
    };
    let (stdout, stderr, status) = tokio::join!(stdout_reader, stderr_reader, wait);
    let status = status?;
    Ok(ShellOutput {
        shell: shell.to_string(),
        command: command.to_string(),
        stdout: stdout?,
        stderr: stderr?,
        exit_code: status
            .code()
            .map_or_else(|| "signal".into(), |code| code.to_string()),
        ok: status.success(),
    })
}

/// Marker appended when output is cut short.
const TRUNCATION_NOTICE: &str = TRUNCATION_MARKER;

/// Length of the trailing bytes that begin a UTF-8 sequence the read did not finish.
///
/// Decoding a raw read chunk would replace a character split across the chunk
/// boundary with U+FFFD, so those bytes stay buffered until the next read
/// completes them. A sequence is at most four bytes, so at most three can be
/// pending.
fn incomplete_utf8_suffix_len(bytes: &[u8]) -> usize {
    for back in 1..=3.min(bytes.len()) {
        let byte = bytes[bytes.len() - back];
        if byte < 0x80 {
            // ASCII never continues a sequence.
            return 0;
        }
        if byte >= 0xC0 {
            let needed = if byte >= 0xF0 {
                4
            } else if byte >= 0xE0 {
                3
            } else {
                2
            };
            return if back < needed { back } else { 0 };
        }
    }
    0
}

/// Drain the pipe until EOF or `deadline`. Bound the card prefix and the rolling
/// context tail separately; only the prefix goes through the live update queue.
async fn read_stream(
    mut stream: impl AsyncRead + Unpin,
    kind: ShellStreamKind,
    updates: Option<mpsc::UnboundedSender<ShellStreamUpdate>>,
    deadline: tokio::time::Instant,
    max_output_bytes: usize,
) -> std::io::Result<CapturedStream> {
    let mut output = Vec::new();
    let mut undecoded = Vec::new();
    let mut tail = None;
    let mut buffer = [0; 4096];
    loop {
        let read = match tokio::time::timeout_at(deadline, stream.read(&mut buffer)).await {
            Ok(read) => read?,
            // The deadline kills the child; return what arrived before it.
            Err(_) => break,
        };
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        let free = max_output_bytes.saturating_sub(output.len());
        let kept = free.min(chunk.len());
        output.extend_from_slice(&chunk[..kept]);
        if kept < chunk.len() {
            // Seed from the prefix so even one extra byte preserves the last line.
            let end = tail.get_or_insert_with(|| VecDeque::from(output.clone()));
            let extra = &chunk[kept.max(chunk.len().saturating_sub(max_output_bytes))..];
            end.drain(..extra.len());
            end.extend(extra);
        }
        if kept == 0 {
            continue;
        }
        if let Some(updates) = &updates {
            undecoded.extend_from_slice(&chunk[..kept]);
            let complete = undecoded.len() - incomplete_utf8_suffix_len(&undecoded);
            if complete > 0 {
                let text = String::from_utf8_lossy(&undecoded[..complete]).into_owned();
                undecoded.drain(..complete);
                let _ = updates.send(ShellStreamUpdate { kind, text });
            }
        }
    }
    let truncated = tail.is_some();
    if let Some(updates) = &updates {
        let mut tail = String::from_utf8_lossy(&undecoded).into_owned();
        if truncated {
            tail.push_str(TRUNCATION_NOTICE);
        }
        if !tail.is_empty() {
            let _ = updates.send(ShellStreamUpdate { kind, text: tail });
        }
    }
    let mut text = String::from_utf8_lossy(&output).into_owned();
    if truncated {
        text.push_str(TRUNCATION_NOTICE);
    }
    Ok(CapturedStream {
        display: text,
        tail: tail.map(|mut bytes| String::from_utf8_lossy(bytes.make_contiguous()).into_owned()),
    })
}

/// On failure, report the smallest byte limit that would fit the result.
fn context_text(output: &ShellOutput, limit: usize) -> Result<String, usize> {
    let ShellOutput {
        shell,
        command,
        stdout,
        stderr,
        exit_code,
        ..
    } = output;
    let format_context = |out: &str, err: &str| {
        format!(
            "Inline shell command executed with {shell}:\n```shell\n{command}\n```\n\
             stdout:\n```text\n{out}\n```\nstderr:\n```text\n{err}\n```\nexit code: {exit_code}"
        )
    };
    let full = format_context("", "").len() + stdout.display.len() + stderr.display.len();
    if full <= limit {
        return Ok(format_context(&stdout.display, &stderr.display));
    }

    let compact = |out: &str, err: &str| {
        format!(
            "{shell}: {command}\n[... = omitted; for full output redirect to private files up front]\n\
             stdout:\n{out}\nstderr:\n{err}\nexit code: {exit_code}"
        )
    };
    let overhead = compact("", "").len();
    let required = full.min(overhead + stdout.minimum() + stderr.minimum());
    let room = limit.checked_sub(overhead).ok_or(required)?;
    // Share the space equally, giving any unused bytes to the longer stream.
    let out_budget = (room / 2)
        .max(room.saturating_sub(stderr.display.len()))
        .min(stdout.display.len());
    let out = stdout.within(out_budget).ok_or(required)?;
    let err = stderr.within(room - out.len()).ok_or(required)?;
    Ok(compact(&out, &err))
}

impl CapturedStream {
    const GAP: &str = "\n...\n";

    fn minimum(&self) -> usize {
        self.display.len().min(Self::GAP.len())
    }

    fn within(&self, budget: usize) -> Option<String> {
        if self.display.len() <= budget {
            return Some(self.display.clone());
        }
        let room = budget.checked_sub(Self::GAP.len())?;
        // As in the bash tool, favor the final diagnostic over the preamble.
        let tail = self.tail.as_ref().unwrap_or(&self.display);
        let first = self.display.ceil_char_boundary(1);
        let last = tail.len() - tail.floor_char_boundary(tail.len().saturating_sub(1));
        let head_room = (room / 4).max(first).min(room.saturating_sub(last));
        let start = &self.display[..self.display.floor_char_boundary(head_room)];
        let end = rho_tools::end_within(tail, room - start.len());
        Some(format!("{start}{}{end}", Self::GAP))
    }
}

pub(super) fn display_text(output: &ShellOutput, included_in_context: bool) -> String {
    let card = display_card(output, included_in_context);
    let mut parts = vec![card.header_text()];
    for fact in &card.facts {
        parts.push(fact.plain_text());
    }
    let body = card.body.plain_lines();
    if !body.is_empty() {
        if !card.facts.is_empty() {
            parts.push(String::new());
        }
        parts.extend(body);
    }
    parts.join("\n")
}

pub(super) fn display_card(output: &ShellOutput, _included_in_context: bool) -> ToolCard {
    ShellCardParts::from_output(output).card()
}

/// The borrowed inputs one shell card renders from.
///
/// Live tasks render straight from their streaming buffers and finished runs
/// from their [`ShellOutput`], without cloning either into the other's shape.
struct ShellCardParts<'a> {
    shell: &'a str,
    command: &'a str,
    stdout: &'a str,
    stderr: &'a str,
    exit_code: &'a str,
    ok: bool,
}

impl<'a> ShellCardParts<'a> {
    fn from_output(output: &'a ShellOutput) -> Self {
        Self {
            shell: &output.shell,
            command: &output.command,
            stdout: &output.stdout.display,
            stderr: &output.stderr.display,
            exit_code: &output.exit_code,
            ok: output.ok,
        }
    }

    /// A still-running task has no exit code yet and owns no failure.
    fn running(task: &'a PendingShellTask) -> Self {
        Self {
            shell: &task.shell,
            command: &task.command,
            stdout: &task.stdout,
            stderr: &task.stderr,
            exit_code: "running",
            ok: true,
        }
    }

    fn card(self) -> ToolCard {
        let prompt = match self.shell.to_ascii_lowercase().as_str() {
            "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe" => "PS",
            _ => "$",
        };
        let status = if self.exit_code == "running" {
            ToolCardStatus::Running
        } else if self.ok {
            ToolCardStatus::Ok
        } else if self.exit_code == "cancelled" {
            ToolCardStatus::Interrupted
        } else {
            ToolCardStatus::Error
        };
        let mut card = ToolCard::new(
            status,
            ToolFamily::FileCommand,
            ToolHeader::shell(prompt, Some(self.command.to_string())),
        );
        if self.exit_code != "running" && !self.ok && self.exit_code != "cancelled" {
            card.push_fact(ToolFact::Meta {
                text: format!("exit {}", self.exit_code),
            });
        }
        let lines = stream_lines(&strip_escapes(self.stdout), &strip_escapes(self.stderr));
        if !lines.is_empty() {
            card.body = ToolBody::Lines(lines);
        }
        card
    }
}

impl super::App {
    pub(super) fn start_inline_shell(
        &mut self,
        mode: InlineShellMode,
        command: String,
    ) -> anyhow::Result<()> {
        if command.is_empty() {
            self.set_status("enter a shell command after ! or !!");
            return Ok(());
        }
        let config = self
            .info
            .services
            .config_repository
            .load_unsettled()
            .unwrap_or_default();
        let shell = resolve_shell(&config.inline_shell);
        self.push_input_history(&format!("{}{command}", mode.history_prefix()));
        let cwd = self.info.runtime.cwd.clone();
        let task_shell = shell.clone();
        let task_command = command.clone();
        let max_output_bytes = config.max_output_bytes;
        let (updates_tx, updates_rx) = mpsc::unbounded_channel();
        self.pending_inline_shells.push(PendingShellTask {
            mode,
            max_output_bytes,
            shell: shell.clone(),
            command: command.clone(),
            stdout: String::new(),
            stderr: String::new(),
            updates: updates_rx,
            handle: tokio::spawn(async move {
                execute_streaming(
                    &task_shell,
                    &task_command,
                    &cwd,
                    Some(updates_tx),
                    max_output_bytes,
                )
                .await
            }),
            render_cache: None,
        });
        self.set_status(format!("running {shell}"));
        Ok(())
    }

    pub(super) fn cancel_inline_shells(&mut self) -> bool {
        if self.pending_inline_shells.is_empty() {
            return false;
        }
        for mut task in std::mem::take(&mut self.pending_inline_shells) {
            task.drain_updates();
            task.handle.abort();
            let output = ShellOutput {
                shell: task.shell,
                command: task.command,
                stdout: task.stdout.into(),
                stderr: task.stderr.into(),
                exit_code: "cancelled".into(),
                ok: false,
            };
            self.insert_entry(&super::Entry::Tool(super::ToolEntry::of_person(
                display_card(&output, task.mode.included_in_context()),
            )));
        }
        self.set_status("inline shell cancelled");
        true
    }

    /// Leave shell mode and restore a normal composer, keeping the typed command text.
    pub(super) fn exit_shell_mode(&mut self) -> bool {
        if self.input_ui.take_shell_mode().is_none() {
            return false;
        }
        self.set_status(self.busy_status_label());
        true
    }

    /// Enter or upgrade shell mode from a leading `!` keypress.
    ///
    /// Shell mode is explicit App state. The composer stores only the command
    /// text, so cursor/home/delete/word/paste coordinates stay ordinary.
    pub(super) fn try_enter_shell_mode_from_bang(&mut self) -> bool {
        if !matches!(self.input_ui.composer(), super::ComposerMode::Input)
            || self.input_ui.cursor() != 0
            || !self.input_ui.text().is_empty()
            || !self.input_ui.paste_segments().is_empty()
        {
            return false;
        }
        match self.input_ui.shell_mode() {
            None => {
                self.input_ui
                    .set_shell_mode(Some(InlineShellMode::IncludeInContext));
                true
            }
            Some(InlineShellMode::IncludeInContext) => {
                self.input_ui
                    .set_shell_mode(Some(InlineShellMode::ExcludeFromContext));
                true
            }
            Some(InlineShellMode::ExcludeFromContext) => true,
        }
    }

    pub(super) fn shell_submission(&self) -> Option<(InlineShellMode, String)> {
        if let Some(mode) = self.input_ui.shell_mode() {
            return Some((mode, self.input_ui.text().trim().to_string()));
        }
        InlineShellMode::parse(self.input_ui.text().trim())
            .map(|(mode, command)| (mode, command.to_string()))
    }

    /// Restore composer text that may still use the historical `!` / `!!` prefix form.
    pub(super) fn apply_composer_text(
        &mut self,
        text: String,
        paste_segments: Vec<super::PasteSegment>,
        submission_mode: super::InputSubmissionMode,
    ) {
        if paste_segments.is_empty() {
            if let Some((mode, command)) = InlineShellMode::parse(text.trim_end()) {
                self.input_ui.set_shell_mode(Some(mode));
                self.input_ui.set_text(command.to_string());
                self.input_ui.clear_paste_segments();
                self.input_ui.set_submission_mode(submission_mode);
                self.input_ui.set_cursor(self.input_char_len());
                self.clamp_command_selection();
                self.clamp_file_selection();
                return;
            }
        }
        self.input_ui.set_shell_mode(None);
        self.input_ui.set_text(text);
        self.input_ui.set_paste_segments(paste_segments);
        self.input_ui.set_submission_mode(submission_mode);
        self.input_ui.set_cursor(self.input_char_len());
        self.clamp_command_selection();
        self.clamp_file_selection();
    }

    pub(super) async fn finish_completed_inline_shells(&mut self) -> anyhow::Result<bool> {
        let mut changed = false;
        for task in &mut self.pending_inline_shells {
            changed |= task.drain_updates();
        }
        while self
            .pending_inline_shells
            .first()
            .is_some_and(|task| task.handle.is_finished())
        {
            let mut task = self.pending_inline_shells.remove(0);
            task.drain_updates();
            self.finish_inline_shell_task(task).await?;
            changed = true;
        }
        Ok(changed)
    }

    async fn finish_inline_shell_task(&mut self, task: PendingShellTask) -> anyhow::Result<()> {
        let output = match task.handle.await? {
            Ok(output) => output,
            Err(error) => {
                self.insert_entry(&super::Entry::Error(format!(
                    "could not run inline shell: {error}"
                )));
                self.set_status("inline shell failed");
                return Ok(());
            }
        };
        let context = task
            .mode
            .included_in_context()
            .then(|| context_text(&output, task.max_output_bytes))
            .transpose();
        let too_small = context.as_ref().err().copied();
        if let Ok(Some(text)) = context {
            // The daemon queues it behind the turn under way. A `!!` card is
            // never sent: it stays on this screen only.
            self.configure_daemon(rho_protocol::SessionChange::Context {
                text,
                display: rho_tools::tool::truncate(
                    format!(
                        "!{}\n\n{}",
                        output.command,
                        display_text(&output, /*included_in_context*/ true)
                    ),
                    task.max_output_bytes,
                ),
            })?;
        }
        self.finish_streams();
        self.insert_entry(&super::Entry::Tool(super::ToolEntry::of_person(
            display_card(&output, task.mode.included_in_context()),
        )));
        self.refresh_git_after_command(Some(output.command.as_str()));
        self.set_status(if let Some(required) = too_small {
            format!(
                "exit {}; not sent: output.max_output_bytes is {}, need {required} bytes",
                output.exit_code, task.max_output_bytes
            )
        } else if output.ok {
            if task.mode.included_in_context() {
                // Sent already; the daemon adds it between turns.
                "shell output included in context".to_string()
            } else {
                "shell output excluded from context".to_string()
            }
        } else {
            format!("shell exited with {}", output.exit_code)
        });
        Ok(())
    }

    pub(super) fn block_pasted_inline_shell(&mut self) -> anyhow::Result<()> {
        self.insert_entry(&super::Entry::Error(
            "inline shell commands cannot start from collapsed pasted content".into(),
        ));
        self.set_status("inline shell paste blocked");
        Ok(())
    }

    pub(super) fn clear_submitted_input(&mut self) {
        self.cancel_all_pending_attachments();
        self.input_ui.clear_submitted();
        self.clamp_command_selection();
    }
}

impl PendingShellTask {
    fn drain_updates(&mut self) -> bool {
        let mut changed = false;
        while let Ok(update) = self.updates.try_recv() {
            match update.kind {
                ShellStreamKind::Stdout => self.stdout.push_str(&update.text),
                ShellStreamKind::Stderr => self.stderr.push_str(&update.text),
            }
            changed = true;
        }
        changed
    }

    fn tool_entry(&self) -> super::ToolEntry {
        super::ToolEntry::new(ShellCardParts::running(self).card(), true, None, None)
    }

    /// Cached render of this task's live card, refreshed only when the output
    /// buffers, width, budgets, or theme changed since the last frame.
    pub(super) fn rendered_lines(
        &mut self,
        width: usize,
        max_tool_output_lines: usize,
        max_image_height: u16,
    ) -> &[ratatui::text::Line<'static>] {
        let theme_generation = super::Theme::generation();
        let syntax_ready = super::syntax::syntax_set_ready();
        let fresh = self.render_cache.as_ref().is_some_and(|cache| {
            cache.stdout_len == self.stdout.len()
                && cache.stderr_len == self.stderr.len()
                && cache.width == width
                && cache.max_tool_output_lines == max_tool_output_lines
                && cache.max_image_height == max_image_height
                && cache.theme_generation == theme_generation
                && cache.syntax_ready == syntax_ready
        });
        if !fresh {
            let lines = super::tool_entry_lines(
                &self.tool_entry(),
                width,
                max_tool_output_lines,
                max_image_height,
            );
            self.render_cache = Some(ShellRenderCache {
                stdout_len: self.stdout.len(),
                stderr_len: self.stderr.len(),
                width,
                max_tool_output_lines,
                max_image_height,
                theme_generation,
                syntax_ready,
                lines,
            });
        }
        &self
            .render_cache
            .as_ref()
            .expect("render cache populated above")
            .lines
    }
}

#[cfg(test)]
#[path = "inline_shell_tests.rs"]
mod tests;
