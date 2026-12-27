//! High-level PTY harness combining controller, screen, and waits.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{bail, Context, Result};

use crate::{
    artifacts::{ArtifactBundle, ArtifactWriter},
    env::RhoLaunchPlan,
    keys::{encode_key, encode_paste, encode_sgr_mouse, Key, MouseButton},
    pty::{PtyController, PtySize},
    screen::ScreenModel,
    timing::{TimingSample, TimingSummary},
};

/// DEC 2026 synchronized update markers: Rho wraps every frame in them.
const FRAME_BEGIN: &[u8] = b"\x1b[?2026h";
const FRAME_END: &[u8] = b"\x1b[?2026l";

/// The complete synchronized frames in `bytes`, from a begin to its end.
fn whole_frames(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        let begin = find(rest, FRAME_BEGIN)?;
        let body = &rest[begin..];
        let end = find(body, FRAME_END)?;
        rest = &body[end + FRAME_END.len()..];
        Some(&body[..end])
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The largest one-based row a cursor position (`CSI row;col H`) names.
fn bottom_addressed_row(frame: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(frame);
    text.split("\x1b[")
        .skip(1)
        .filter_map(|sequence| {
            let end = sequence.find(|c: char| !(c.is_ascii_digit() || c == ';'))?;
            if !sequence[end..].starts_with('H') {
                return None;
            }
            sequence[..end].split(';').next()?.parse().ok()
        })
        .max()
}

/// Descriptive timeout used by wait helpers.
#[derive(Clone, Copy, Debug)]
pub struct WaitTimeout {
    pub duration: Duration,
    pub label: &'static str,
}

impl WaitTimeout {
    pub const fn new(duration: Duration, label: &'static str) -> Self {
        Self { duration, label }
    }

    pub const fn secs(secs: u64, label: &'static str) -> Self {
        Self::new(Duration::from_secs(secs), label)
    }

    pub const fn millis(millis: u64, label: &'static str) -> Self {
        Self::new(Duration::from_millis(millis), label)
    }
}

/// Combined PTY controller + virtual screen.
pub struct PtyHarness {
    pty: PtyController,
    screen: ScreenModel,
    raw_output: Vec<u8>,
    action_log: Vec<String>,
    env: Vec<(String, String)>,
    cwd: Option<PathBuf>,
    scenario: String,
    phase: String,
    /// The phase the scenario named and has not ended, for its picture.
    open_phase: Option<String>,
    timing: TimingSummary,
    record_timing: bool,
    artifact_writer: Option<ArtifactWriter>,
    started_at: Instant,
}

impl PtyHarness {
    pub fn spawn(plan: &RhoLaunchPlan) -> Result<Self> {
        Self::spawn_named(plan, "unnamed")
    }

    pub fn spawn_named(plan: &RhoLaunchPlan, scenario: impl Into<String>) -> Result<Self> {
        let args = plan.args.iter().map(String::as_str).collect::<Vec<_>>();
        let env = plan
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>();
        let pty = PtyController::spawn_answering(
            &plan.binary,
            plan.size,
            &args,
            &env,
            Some(plan.cwd.as_path()),
            plan.query_replies.clone(),
        )?;
        let screen = ScreenModel::new(plan.size.rows, plan.size.cols);
        let mut harness = Self {
            pty,
            screen,
            raw_output: Vec::new(),
            action_log: Vec::new(),
            env: plan.env.clone(),
            cwd: Some(plan.cwd.clone()),
            scenario: scenario.into(),
            phase: "spawn".into(),
            open_phase: Some("spawn".into()),
            timing: TimingSummary::default(),
            record_timing: false,
            artifact_writer: None,
            started_at: Instant::now(),
        };
        harness.log(format!(
            "spawn {} args={:?} size={}x{}",
            plan.binary.display(),
            plan.args,
            plan.size.rows,
            plan.size.cols
        ));
        Ok(harness)
    }

    /// Spawn an arbitrary binary for harness self-tests.
    pub fn spawn_command(
        binary: &Path,
        args: &[&str],
        size: PtySize,
        env: &[(String, String)],
        cwd: Option<&Path>,
        scenario: &str,
    ) -> Result<Self> {
        let env_refs = env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect::<Vec<_>>();
        let pty = PtyController::spawn(binary, size, args, &env_refs, cwd)?;
        Ok(Self {
            pty,
            screen: ScreenModel::new(size.rows, size.cols),
            raw_output: Vec::new(),
            action_log: vec![format!("spawn_command {}", binary.display())],
            env: env.to_vec(),
            cwd: cwd.map(Path::to_path_buf),
            scenario: scenario.into(),
            phase: "spawn".into(),
            open_phase: Some("spawn".into()),
            timing: TimingSummary::default(),
            record_timing: false,
            artifact_writer: None,
            started_at: Instant::now(),
        })
    }

    pub fn enable_timing(&mut self, enabled: bool) {
        self.record_timing = enabled;
    }

    pub fn set_artifact_writer(&mut self, writer: ArtifactWriter) {
        self.artifact_writer = Some(writer);
    }

    /// Starts a phase, which ends the one before it. `--shots` takes a
    /// picture of the screen as each phase ends, so wait for what the phase
    /// is to show before starting the next.
    pub fn set_phase(&mut self, phase: impl Into<String>) {
        self.end_phase();
        let phase = phase.into();
        self.open_phase = Some(phase.clone());
        self.note_phase(phase);
    }

    fn end_phase(&mut self) {
        if let Some(phase) = self.open_phase.take() {
            crate::shots::take(&phase, &self.screen);
        }
    }

    /// Names what the harness itself does within the scenario's phase.
    fn note_phase(&mut self, phase: impl Into<String>) {
        self.phase = phase.into();
        self.log(format!("phase {}", self.phase));
    }

    pub fn screen(&self) -> &ScreenModel {
        &self.screen
    }

    pub fn raw_output(&self) -> &[u8] {
        &self.raw_output
    }

    pub fn action_log(&self) -> &[String] {
        &self.action_log
    }

    pub(crate) fn working_directory(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub fn timing(&self) -> &TimingSummary {
        &self.timing
    }

    pub fn log(&mut self, message: impl Into<String>) {
        let elapsed = self.started_at.elapsed().as_millis();
        self.action_log
            .push(format!("[+{elapsed}ms] {}", message.into()));
    }

    pub fn inject_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.log(format!("inject {} bytes", bytes.len()));
        self.pty.inject_bytes(bytes)
    }

    pub fn inject_key(&mut self, key: &Key) -> Result<()> {
        self.log(format!("key {key:?}"));
        self.inject_bytes(&encode_key(key))
    }

    pub fn type_text(&mut self, text: &str) -> Result<()> {
        self.log(format!("type {text:?}"));
        // Deliver characters with human-like spacing so Rho's paste-burst
        // detector does not treat harness input as a clipboard paste.
        for ch in text.chars() {
            let mut buf = [0u8; 4];
            let encoded = ch.encode_utf8(&mut buf);
            self.inject_bytes(encoded.as_bytes())?;
            // timing-ok: key pacing keeps Rho's paste-burst detector from reading typing as a paste.
            std::thread::sleep(Duration::from_millis(20));
            self.poll(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Types `text` as one write of plain keys into a focused field that has
    /// no paste-burst detection, such as a picker filter or a text input, and
    /// waits until the field echoes it left of the cursor. That echo proves
    /// Rho consumed every key, so later waits cannot match the pre-typing
    /// screen. The composers would buffer the burst as a paste and masked
    /// fields never echo; use the paced `type_text` for both.
    pub fn type_into_field(&mut self, text: &str) -> Result<()> {
        self.log(format!("type into field {text:?}"));
        self.inject_bytes(text.as_bytes())?;
        self.wait_for_screen(
            &format!("field echo {text:?}"),
            // Same budget as the scenario `SETTLE` waits that followed typing.
            WaitTimeout::secs(10, "typed field echo"),
            |screen| screen.text_before_cursor().ends_with(text),
        )
    }

    pub fn submit_text(&mut self, text: &str) -> Result<()> {
        // Bracketed paste is one event and clears the plain-key burst state,
        // so the next Enter submits even if both arrive in the same read.
        self.paste(text)?;
        self.inject_key(&Key::Enter)
    }

    /// Outlast the composer's 120 ms plain-key paste Enter suppression window.
    /// The window is timed from when Rho reads the last key, so wait for the
    /// typed text to render before calling this when the runner may stall.
    pub fn settle_plain_text_input(&mut self) {
        // The 30 ms margin keeps the test beyond the product deadline even when
        // the final key and harness clock reads straddle a scheduler tick.
        let deadline = Instant::now() + Duration::from_millis(150);
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            self.poll(remaining.min(Duration::from_millis(20)));
            // timing-ok: outlasts the product's paste-burst Enter window, which is timed.
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn paste(&mut self, text: &str) -> Result<()> {
        self.log(format!("paste {} chars", text.chars().count()));
        self.inject_bytes(&encode_paste(text))
    }

    pub fn mouse(&mut self, button: MouseButton, col: u16, row: u16, press: bool) -> Result<()> {
        self.log(format!(
            "mouse {button:?} col={col} row={row} press={press}"
        ));
        self.inject_bytes(&encode_sgr_mouse(button, col, row, press))
    }

    /// Move the pointer without holding a button (SGR motion event).
    pub fn mouse_move(&mut self, col: u16, row: u16) -> Result<()> {
        self.mouse(MouseButton::Motion, col, row, true)
    }

    /// Drag with the left button held.
    pub fn mouse_drag(&mut self, col: u16, row: u16) -> Result<()> {
        self.mouse(MouseButton::LeftDrag, col, row, true)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        self.log(format!("resize {rows}x{cols}"));
        self.pty.resize(rows, cols)?;
        self.screen.resize(rows, cols);
        Ok(())
    }

    /// Resizes, then waits for the repaint the resize triggers. Until it
    /// lands the model holds the old frame truncated to the new size, which a
    /// later check could match. Takes the first synchronized frame after the
    /// resize that stays within the new rows, so a frame Rho drew for a
    /// taller screen never counts; call it while Rho is otherwise idle.
    pub fn resize_and_wait_repaint(&mut self, rows: u16, cols: u16) -> Result<()> {
        self.resize_and_wait_for_frame(rows, cols, |bottom| bottom <= rows)
    }

    /// [`Self::resize_and_wait_repaint`] for a surface that paints the whole
    /// height, such as the session view: the repaint must address the new
    /// bottom row, so no frame drawn for the old size counts even while Rho
    /// is still drawing.
    pub fn resize_and_wait_full_repaint(&mut self, rows: u16, cols: u16) -> Result<()> {
        self.resize_and_wait_for_frame(rows, cols, |bottom| bottom == rows)
    }

    fn resize_and_wait_for_frame(
        &mut self,
        rows: u16,
        cols: u16,
        repaint: impl Fn(u16) -> bool,
    ) -> Result<()> {
        let since = self.raw_output.len();
        self.resize(rows, cols)?;
        self.wait_named(
            &format!("repaint at {rows}x{cols}"),
            // Same budget as the scenario `SETTLE` waits.
            WaitTimeout::secs(10, "resize repaint"),
            |harness| {
                whole_frames(&harness.raw_output[since..])
                    .any(|frame| bottom_addressed_row(frame).is_some_and(&repaint))
            },
            |_| String::new(),
        )
    }

    /// Pull available output into the screen model.
    ///
    /// Observes for the whole `budget`, so negative checks ("X must not appear
    /// within N ms") can rely on it. Condition waits use [`Self::pump`].
    pub fn poll(&mut self, budget: Duration) {
        let bytes = self.pty.drain(budget);
        self.ingest(&bytes);
    }

    /// Pull output into the screen model, returning as soon as any arrives or
    /// after `max_wait` without output. Use it in loops that recheck a
    /// condition each turn; it wakes on the frame that satisfies the condition
    /// instead of sleeping out a fixed poll budget.
    pub fn pump(&mut self, max_wait: Duration) {
        let started = Instant::now();
        let Some(mut bytes) = self.pty.recv_chunk(max_wait) else {
            // After reader EOF `recv_chunk` returns at once; keep callers paced.
            // timing-ok: poll pacing inside the tripwire wait helpers.
            std::thread::sleep(max_wait.saturating_sub(started.elapsed()));
            return;
        };
        while let Some(chunk) = self.pty.recv_chunk(Duration::ZERO) {
            bytes.extend(chunk);
        }
        self.ingest(&bytes);
    }

    fn ingest(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.raw_output.extend_from_slice(bytes);
        self.screen.process(bytes);
        let replies = self.screen.take_terminal_replies();
        if !replies.is_empty() {
            if let Err(error) = self.pty.inject_bytes(&replies) {
                // Ingest is best-effort; keep the cause in failure artifacts
                // if a live child subsequently times out waiting for a reply.
                self.log(format!("could not answer terminal query: {error}"));
            }
        }
    }

    /// Pump output until `met` holds, the child exits, or `timeout` passes.
    /// Checks before each pump, so a condition that already holds costs no
    /// PTY wait. Callers wait on transitions whose pre-state fails `met`.
    fn wait_until(&mut self, timeout: Duration, met: impl Fn(&Self) -> bool) -> WaitEnd {
        let deadline = Instant::now() + timeout;
        loop {
            self.pump(Duration::ZERO);
            if met(self) {
                return WaitEnd::Met;
            }
            if !self.pty.is_running() {
                // The satisfying output can race the exit; drain once more.
                self.poll(Duration::from_millis(50));
                return if met(self) {
                    WaitEnd::Met
                } else {
                    WaitEnd::ChildExited
                };
            }
            if Instant::now() >= deadline {
                return WaitEnd::TimedOut;
            }
            self.pump(Duration::from_millis(25));
        }
    }

    /// Runs [`Self::wait_until`] as a named wait: `what` labels the phase, the
    /// log line, and failures; `detail` adds context to a timeout failure.
    fn wait_named(
        &mut self,
        what: &str,
        timeout: WaitTimeout,
        met: impl Fn(&Self) -> bool,
        detail: impl Fn(&Self) -> String,
    ) -> Result<()> {
        self.note_phase(format!("wait_for:{what}"));
        let started = Instant::now();
        match self.wait_until(timeout.duration, met) {
            WaitEnd::Met => {
                if self.record_timing {
                    self.timing
                        .push(TimingSample::new(what.to_owned(), started.elapsed()));
                }
                self.log(format!("observed {what}"));
                Ok(())
            }
            WaitEnd::ChildExited => self.fail_unit(format!(
                "child exited before {what} during {}",
                timeout.label
            )),
            WaitEnd::TimedOut => {
                // A frame Rho never finished leaves the screen on the last
                // whole frame; name that instead of a bare timeout.
                let open_frame = if self.screen.frame_open() {
                    "; a synchronized update is still open"
                } else {
                    ""
                };
                self.fail_unit(format!(
                    "timeout waiting for {what} ({}){}{open_frame}",
                    timeout.label,
                    detail(self)
                ))
            }
        }
    }

    pub fn raw_sequence_occurrences(&self, sequence: &[u8]) -> usize {
        if sequence.is_empty() {
            return 0;
        }
        self.raw_output
            .windows(sequence.len())
            .filter(|bytes| *bytes == sequence)
            .count()
    }

    pub fn wait_for_raw_sequence_occurrences(
        &mut self,
        sequence: &[u8],
        expected: usize,
        timeout: WaitTimeout,
    ) -> Result<()> {
        self.wait_named(
            &format!("raw sequence {expected} times"),
            timeout,
            |harness| harness.raw_sequence_occurrences(sequence) >= expected,
            |_| String::new(),
        )
    }

    pub fn wait_for_text(&mut self, needle: &str, timeout: WaitTimeout) -> Result<()> {
        self.wait_named(
            &format!("text {needle:?}"),
            timeout,
            |harness| harness.screen.contains_text(needle),
            |_| String::new(),
        )
    }

    /// Wait until the turn that shows `reply`, which its prompt must not hold,
    /// is over.
    pub fn wait_for_turn_end(&mut self, reply: &str, timeout: WaitTimeout) -> Result<()> {
        self.wait_for_screen(
            &format!("the end of the turn that says {reply:?}"),
            timeout,
            |screen| screen.turn_ended_after(reply),
        )
    }

    /// Wait until `met` holds for the reconstructed screen. For conditions the
    /// named waits cannot express, such as one row's text or a pair of rows.
    pub fn wait_for_screen(
        &mut self,
        what: &str,
        timeout: WaitTimeout,
        met: impl Fn(&ScreenModel) -> bool,
    ) -> Result<()> {
        self.wait_named(
            what,
            timeout,
            |harness| met(&harness.screen),
            |_| String::new(),
        )
    }

    /// Wait until DECTCEM is off. Ratatui flushes hide-cursor after the cell
    /// buffer, so overlay title text can appear a frame before the caret hides.
    pub fn wait_for_hidden_cursor(&mut self, timeout: WaitTimeout) -> Result<()> {
        self.wait_named(
            "hidden caret",
            timeout,
            |harness| harness.screen.hide_cursor(),
            Self::cursor_detail,
        )
    }

    /// Wait until DECTCEM is on after a modal surface returns to the composer.
    pub fn wait_for_visible_cursor(&mut self, timeout: WaitTimeout) -> Result<()> {
        self.wait_named(
            "visible caret",
            timeout,
            |harness| !harness.screen.hide_cursor(),
            Self::cursor_detail,
        )
    }

    /// Wait for a visible caret at `(row, column)`, including the cursor flush
    /// that can follow text paint. Quiet output alone does not prove a key ran.
    pub(crate) fn wait_for_cursor(
        &mut self,
        position: (u16, u16),
        timeout: WaitTimeout,
    ) -> Result<()> {
        self.wait_named(
            &format!("caret at {position:?}"),
            timeout,
            |harness| !harness.screen.hide_cursor() && harness.screen.cursor() == position,
            Self::cursor_detail,
        )
    }

    fn cursor_detail(&self) -> String {
        format!("; cursor at {:?}", self.screen.cursor())
    }

    /// Wait until `needle` is off the screen. The counterpart to
    /// [`Self::wait_for_text`], for steps that must know something is gone
    /// before acting, such as a composer clearing on submit.
    pub fn wait_for_text_gone(&mut self, needle: &str, timeout: WaitTimeout) -> Result<()> {
        self.wait_named(
            &format!("text {needle:?} to leave the screen"),
            timeout,
            |harness| !harness.screen.contains_text(needle),
            |_| String::new(),
        )
    }

    pub fn wait_for_quiet(&mut self, quiet_for: Duration, timeout: WaitTimeout) -> Result<()> {
        self.note_phase("wait_for_quiet");
        let started = Instant::now();
        let deadline = started + timeout.duration;
        let mut last_change = Instant::now();
        let mut last_len = self.raw_output.len();
        loop {
            self.poll(Duration::from_millis(20));
            if self.raw_output.len() != last_len {
                last_len = self.raw_output.len();
                last_change = Instant::now();
            }
            if last_change.elapsed() >= quiet_for {
                if self.record_timing {
                    self.timing
                        .push(TimingSample::new("wait_for_quiet", started.elapsed()));
                }
                self.log("screen quiet");
                return Ok(());
            }
            if Instant::now() >= deadline {
                return self.fail_unit(format!(
                    "timeout waiting for quiet window ({})",
                    timeout.label
                ));
            }
        }
    }

    pub fn wait_for_exit(&mut self, timeout: WaitTimeout) -> Result<u32> {
        self.end_phase();
        self.note_phase("wait_for_exit");
        match self.poll_for_exit(timeout)? {
            Some(code) => Ok(code),
            None => self.fail_code(format!(
                "timeout waiting for child exit ({})",
                timeout.label
            )),
        }
    }

    /// Wait for the child to exit without writing a failure artifact on
    /// timeout. Used by retry paths that must not report FAIL until every
    /// attempt is exhausted.
    fn poll_for_exit(&mut self, timeout: WaitTimeout) -> Result<Option<u32>> {
        let started = Instant::now();
        // Keep draining while waiting so restoration sequences are captured.
        let deadline = started + timeout.duration;
        let mut saw_clean_exit_marker = false;
        loop {
            self.pump(Duration::from_millis(20));
            if !saw_clean_exit_marker && self.observed_clean_exit_marker() {
                saw_clean_exit_marker = true;
                self.log("observed clean TUI exit marker");
            }
            // `pump` paces the loop; reap without a second sleep.
            if let Some(code) = self.pty.wait_exit(Duration::ZERO)? {
                if self.record_timing {
                    self.timing
                        .push(TimingSample::new("wait_for_exit", started.elapsed()));
                }
                self.log(format!("exit code {code}"));
                // Final drain after exit.
                self.poll(Duration::from_millis(50));
                return Ok(Some(code));
            }
            if Instant::now() >= deadline {
                // On some macOS runners the process prints the post-TUI resume
                // summary but lingers before reaping. Reap one that showed the
                // clean exit path only at the deadline: an earlier kill can
                // drop the rest of the receipt, which a loaded ConPTY may not
                // have drawn yet when its first line shows (#1915).
                if saw_clean_exit_marker {
                    self.log("force-reaping child after clean TUI exit markers");
                    let _ = self.pty.kill();
                    self.poll(Duration::from_millis(50));
                    if self.record_timing {
                        self.timing
                            .push(TimingSample::new("wait_for_exit", started.elapsed()));
                    }
                    return Ok(Some(0));
                }
                self.log(format!(
                    "exit probe timed out ({}); child still running",
                    timeout.label
                ));
                return Ok(None);
            }
        }
    }

    fn observed_clean_exit_marker(&self) -> bool {
        const MARKERS: &[&str] = &["Resume this session", "session saved", "exiting rho"];
        let screen = self.screen.contents();
        if MARKERS.iter().any(|marker| screen.contains(marker)) {
            return true;
        }
        let raw = String::from_utf8_lossy(&self.raw_output);
        MARKERS.iter().any(|marker| raw.contains(marker))
    }

    pub fn assert_screen_contains(&mut self, needle: &str) -> Result<()> {
        self.poll(Duration::from_millis(10));
        if self.screen.contains_text(needle) {
            Ok(())
        } else {
            self.fail_unit(format!("screen missing text {needle:?}"))
        }
    }

    pub fn assert_screen_lacks(&mut self, needle: &str) -> Result<()> {
        self.poll(Duration::from_millis(10));
        if self.screen.contains_text(needle) {
            self.fail_unit(format!("screen still shows text {needle:?}"))
        } else {
            Ok(())
        }
    }

    pub fn assert_raw_contains(&mut self, needle: &[u8]) -> Result<()> {
        self.poll(Duration::from_millis(10));
        if self
            .raw_output
            .windows(needle.len())
            .any(|window| window == needle)
        {
            Ok(())
        } else {
            self.fail_unit(format!(
                "raw PTY output missing bytes {}",
                String::from_utf8_lossy(needle)
            ))
        }
    }

    pub fn quit_with_exit_command(&mut self) -> Result<u32> {
        self.end_phase();
        self.note_phase("quit_with_/exit");
        // Dismiss overlays, then paste /exit like every other submitted
        // command. Esc is CSI-u, so it cannot merge with the paste introducer;
        // pasting also skips the 120 ms Enter suppression that typed input can
        // trip when runner load collapses keys into a paste burst.
        self.inject_key(&Key::Esc)?;
        self.paste("/exit")?;
        self.wait_for_text("/exit", WaitTimeout::secs(10, "/exit in composer"))?;
        self.inject_key(&Key::Enter)?;
        match self.wait_for_exit(WaitTimeout::secs(10, "exit after /exit")) {
            Ok(code) => Ok(code),
            Err(err) => {
                // Tear the child down so a stuck session does not poison the
                // rest of the suite, but still surface the /exit failure so a
                // broken exit command cannot hide behind cleanup.
                self.log(format!(
                    "/exit did not terminate the child: {err:#}; cleaning up"
                ));
                let _ = self.inject_key(&Key::Ctrl('c'));
                self.poll(Duration::from_millis(100));
                let _ = self.inject_key(&Key::Ctrl('c'));
                let _ = self.poll_for_exit(WaitTimeout::secs(10, "cleanup after failed /exit"));
                if self.is_running() {
                    let _ = self.kill();
                }
                Err(err).context("/exit did not terminate the child")
            }
        }
    }

    pub fn quit_with_ctrl_c(&mut self) -> Result<u32> {
        self.end_phase();
        self.note_phase("quit_with_ctrl_c");
        // First ctrl-c clears input; second exits.
        self.inject_key(&Key::Ctrl('c'))?;
        self.poll(Duration::from_millis(100));
        self.inject_key(&Key::Ctrl('c'))?;
        self.wait_for_exit(WaitTimeout::secs(15, "exit after ctrl-c"))
    }

    pub fn is_running(&mut self) -> bool {
        self.pty.is_running()
    }

    #[cfg(unix)]
    pub fn child_pid(&self) -> Option<u32> {
        self.pty.child_pid()
    }

    pub fn kill(&mut self) -> Result<()> {
        self.log("kill child");
        self.pty.kill()
    }

    fn fail_unit(&mut self, message: impl Into<String>) -> Result<()> {
        self.fail_message(message)
    }

    fn fail_code(&mut self, message: impl Into<String>) -> Result<u32> {
        self.fail_message(message)?;
        unreachable!("fail_message always returns Err")
    }

    fn fail_message(&mut self, message: impl Into<String>) -> Result<()> {
        let message = message.into();
        self.log(format!("FAIL: {message}"));
        let size = self.pty.size();
        let exit_code = self.pty.wait_exit(Duration::from_millis(10)).ok().flatten();
        let bundle = ArtifactBundle {
            scenario: self.scenario.clone(),
            phase: self.phase.clone(),
            message: message.clone(),
            rows: size.rows,
            cols: size.cols,
            exit_code,
            action_log: self.action_log.clone(),
            screen: self.screen.debug_dump(),
            timing: Some(self.timing.clone()),
            env: redact_env(&self.env),
        };
        if let Some(writer) = &self.artifact_writer {
            match writer.write(&bundle, &self.raw_output) {
                Ok(path) => {
                    bail!(
                        "{message}\nphase={}\nscreen:\n{}\nartifacts: {}\nactions:\n{}",
                        self.phase,
                        bundle.screen,
                        path.display(),
                        self.action_log.join("\n")
                    );
                }
                Err(error) => {
                    bail!(
                        "{message}\nphase={}\nscreen:\n{}\nartifact write failed: {error:#}\nactions:\n{}",
                        self.phase,
                        bundle.screen,
                        self.action_log.join("\n")
                    );
                }
            }
        }
        bail!(
            "{message}\nphase={}\nscreen:\n{}\nactions:\n{}",
            self.phase,
            bundle.screen,
            self.action_log.join("\n")
        )
    }
}

impl Drop for PtyHarness {
    /// Ends the last phase, also when a scenario fails in it.
    fn drop(&mut self) {
        self.end_phase();
    }
}

/// How [`PtyHarness::wait_until`] stopped.
enum WaitEnd {
    Met,
    ChildExited,
    TimedOut,
}

fn redact_env(env: &[(String, String)]) -> Vec<(String, String)> {
    env.iter()
        .map(|(key, value)| {
            let upper = key.to_ascii_uppercase();
            if upper.contains("KEY")
                || upper.contains("TOKEN")
                || upper.contains("SECRET")
                || upper.contains("PASSWORD")
            {
                (key.clone(), "<redacted>".into())
            } else {
                (key.clone(), value.clone())
            }
        })
        .collect()
}
