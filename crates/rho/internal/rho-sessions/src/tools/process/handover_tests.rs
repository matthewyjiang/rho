use std::{sync::Arc, time::Duration};

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_sdk::{
    tool::ToolOutput, ScopedWorkspacePolicy, ToolHost, ToolHostCall, ToolHostEvent, ToolHostRun,
    Workspace,
};
use rho_tools::{shell_tool, ShellToolOptions};
use serde_json::{json, Value};

use super::super::{Chunk, ProcessLimits, ProcessNotification, Snapshot};
use super::*;
use crate::tools::code_mode::{CodeModeSurface, CODEMODE_TOOL_NAME};

/// Bounds each wait on a real process event; a hang fails.
const TRIPWIRE: Duration = Duration::from_secs(30);

/// Large enough that no test's output is cut anywhere.
const ROOMY: usize = 64 * 1024 * 1024;

#[cfg(unix)]
const SHELL: &str = "bash";
#[cfg(windows)]
const SHELL: &str = "powershell";

/// Prints `one`, waits until the file `gate` exists, prints `two` and exits
/// with 3. It says it printed with the file `ready`.
#[cfg(unix)]
const TWO_PARTS: &str =
    "echo one; touch ready; until [ -e gate ]; do sleep 0.01; done; echo two; exit 3";
#[cfg(windows)]
const TWO_PARTS: &str = "[Console]::Out.Write(\"one`n\"); New-Item ready | Out-Null; while (-not (Test-Path gate)) { Start-Sleep -Milliseconds 10 }; [Console]::Out.Write(\"two`n\"); exit 3";

/// Tokio's clock, which moves only when the test moves it: it would run ahead
/// on its own whenever the runtime waits for a real process.
struct Clock(std::sync::mpsc::Sender<()>);

impl Clock {
    fn hold() -> Self {
        tokio::time::pause();
        let (release, held) = std::sync::mpsc::channel();
        // Tokio doesn't move a paused clock while a blocking task runs.
        tokio::task::spawn_blocking(move || held.recv());
        Self(release)
    }

    /// Moves it past every timer due within `by`: timers fire on whole
    /// milliseconds, rounded up.
    async fn advance(&self, by: Duration) {
        tokio::time::advance(by + Duration::from_millis(1)).await;
    }

    /// Lets it run again, for waits on real events.
    fn release(self) {
        tokio::time::resume();
        let Self(release) = self;
        drop(release);
    }
}

/// A shell tool that hands over to `manager`, in a directory of its own.
struct Shell {
    manager: ProcessManager,
    host: ToolHost,
    dir: tempfile::TempDir,
}

impl Shell {
    fn new(max_live: usize) -> Self {
        Self::with_options(max_live, ShellToolOptions::new())
    }

    fn with_options(max_live: usize, options: ShellToolOptions) -> Self {
        Self::with_host(max_live, options, |manager| Arc::new(manager.clone()))
    }

    fn with_host(
        max_live: usize,
        options: ShellToolOptions,
        host_for: impl FnOnce(&ProcessManager) -> Arc<dyn LongCommands>,
    ) -> Self {
        let manager = ProcessManager::new(ProcessLimits {
            max_live,
            max_bytes: ROOMY,
            max_chunks: usize::MAX,
            ..ProcessLimits::default()
        });
        let dir = tempfile::tempdir().unwrap();
        let tool = shell_tool(
            options
                .max_output_bytes(ROOMY)
                .long_commands(HAND_OVER_AFTER, host_for(&manager)),
        );
        let surface = Arc::new(CodeModeSurface::default());
        surface.sync(std::slice::from_ref(&tool));
        let builder = ToolHost::builder()
            .workspace(Workspace::new(dir.path()).unwrap())
            .workspace_policy(
                ScopedWorkspacePolicy::new()
                    .allow_read_paths()
                    .allow_processes(),
            )
            .tool_shared(tool);
        let host = surface
            .orchestration_tools()
            .into_iter()
            .fold(builder, |builder, tool| builder.tool_shared(tool))
            .build()
            .unwrap();
        Self { manager, host, dir }
    }

    fn start(&self, arguments: Value) -> ToolHostRun {
        self.host
            .start(ToolHostCall::new(SHELL, arguments))
            .unwrap()
    }

    /// Runs `command` up to its hand-over, once it said it is `ready`, and
    /// has the output before that read.
    async fn hand_over(&self, clock: &Clock, arguments: Value) -> ToolOutput {
        let mut run = self.start(arguments);
        self.ready(&mut run).await;
        see_output(clock, &mut run).await;
        clock.advance(HAND_OVER_AFTER).await;
        run.outcome().await.unwrap()
    }

    async fn ready(&self, run: &mut ToolHostRun) {
        let ready = self.dir.path().join("ready");
        // The call starts its command only while something drives it.
        let started = tokio::task::spawn_blocking(move || {
            while !ready.exists() {
                std::thread::yield_now();
            }
        });
        tokio::select! {
            started = started => started.unwrap(),
            output = async { while run.next_event().await.is_some() {} run.outcome().await } => {
                panic!("the command ended before it was ready: {output:?}")
            }
        }
    }

    fn open_gate(&self) {
        std::fs::write(self.dir.path().join("gate"), "").unwrap();
    }

    async fn next_news(&self) -> Vec<ProcessNotification> {
        loop {
            let notified = self.manager.notified_owned();
            let news = self.manager.take_notifications();
            if !news.is_empty() {
                return news;
            }
            tokio::time::timeout(TRIPWIRE, notified)
                .await
                .expect("the process should end");
        }
    }

    async fn poll(&self, id: &str, cursor: u64) -> Snapshot {
        self.manager
            .poll(id, Some(cursor), Duration::ZERO)
            .await
            .unwrap()
    }
}

/// Moves `clock` in steps until the call reported output, which the command
/// has printed: else the clock could get to the hand-over first.
async fn see_output(clock: &Clock, run: &mut ToolHostRun) {
    loop {
        clock.advance(Duration::from_millis(50)).await;
        if let Some(event) = run.next_event().now_or_never() {
            let event = event.expect("the command still runs");
            if matches!(event, ToolHostEvent::Progress(progress) if !progress.message().is_empty())
            {
                return;
            }
        }
    }
}

fn process_id(output: &ToolOutput) -> String {
    let data = output.structured_content().unwrap();
    data["process_id"].as_str().unwrap().to_owned()
}

fn stdout(chunks: &[Chunk]) -> String {
    let chunks = chunks.iter();
    chunks
        .filter(|chunk| chunk.stream == Stream::Stdout)
        .map(|chunk| chunk.text.as_str())
        .collect()
}

// Covers: a command that takes long comes back with its output so far and
// goes on, even at the limit of live processes; its end is told once, and the
// record has all of its output, of which the agent has read the first part.
// Owner: process hand-over
#[tokio::test]
async fn a_command_that_takes_long_goes_on_as_a_task() {
    let clock = Clock::hold();
    let shell = Shell::new(/*max_live*/ 0);

    let output = shell
        .hand_over(
            &clock,
            json!({"command": TWO_PARTS, "title": "Run two parts"}),
        )
        .await;
    let id = process_id(&output);
    assert_eq!(shell.manager.title(&id).as_deref(), Some("Run two parts"));
    let shown = rho_tools::parse_shell_content(output.content());
    assert_eq!(
        (shown.running, shown.duration_ms, shown.stdout.trim_end()),
        (true, Some(120_000), "one")
    );
    assert!(output.content().contains(&id), "{}", output.content());
    assert_eq!(output.structured_content().unwrap()["state"], "running");
    // Hooks are told of a process only once it ended.
    assert_eq!(
        (output.is_failure(), output.process_result()),
        (false, None)
    );
    assert!(shell.manager.has_live_task());
    assert!(!shell.manager.has_pending_notification());

    clock.release();
    shell.open_gate();
    let news = shell.next_news().await;
    assert_eq!(news.len(), 1);
    assert_eq!(
        (news[0].state, news[0].exit_code, news[0].output.as_str()),
        (State::Exited, Some(3), "one\ntwo\n")
    );
    assert!(shell.manager.take_notifications().is_empty());
    let read_to = shell.manager.get(&id).unwrap().lock().unwrap().read_to;
    assert_eq!(stdout(&shell.poll(&id, read_to).await.chunks), "two\n");
}

// Covers: a command that ends in the very moment of the hand-over is told
// once, with all its output, by its call or by a notification. So is one
// that is stopped then: it is killed with its call or goes on whole.
// Owner: process hand-over
#[cfg(unix)]
#[tokio::test]
async fn an_end_at_the_hand_over_is_told_once() {
    let command = "echo one; touch ready; read -r _ < gate; echo two";
    for round in 0..120 {
        let clock = Clock::hold();
        let shell = Shell::new(/*max_live*/ 16);
        let gate = shell.dir.path().join("gate");
        let made = std::process::Command::new("mkfifo").arg(&gate).status();
        assert!(made.unwrap().success());
        let mut run = shell.start(json!({"command": command}));
        shell.ready(&mut run).await;
        see_output(&clock, &mut run).await;

        let cancelled = round % 4 == 3;
        // Kept: what no one read is gone with the last end.
        let mut opened = None;
        if cancelled {
            run.cancel();
        } else {
            // Opens at once: the command waits at the other end or soon will.
            use std::io::Write as _;
            let gate = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&gate);
            let mut gate = gate.unwrap();
            gate.write_all(b"go\n").unwrap();
            opened = Some(gate);
        }
        // Lets the end get further ahead of the clock from round to round.
        for _ in 0..round * 20 {
            tokio::task::yield_now().await;
        }
        if round % 3 == 0 {
            shell.manager.request_hand_over();
        } else {
            clock.advance(HAND_OVER_AFTER).await;
        }
        clock.release();
        let output = tokio::time::timeout(TRIPWIRE, run.outcome()).await.unwrap();

        let handed_over = output.as_ref().is_ok_and(rho_tools::is_still_running);
        if !handed_over {
            assert!(shell.manager.kept_summaries().is_empty(), "round {round}");
            match output {
                Ok(output) => assert!(output.content().starts_with("stdout:\none\ntwo\n")),
                Err(error) => assert!(cancelled, "round {round}: {error}"),
            }
        } else if cancelled {
            assert!(shell.manager.has_live_task(), "round {round}");
        } else {
            let news = shell.next_news().await;
            assert_eq!(news.len(), 1, "round {round}");
            assert_eq!(
                (news[0].state, news[0].exit_code, news[0].output.as_str()),
                (State::Exited, Some(0), "one\ntwo\n"),
                "round {round}"
            );
        }
        shell.manager.shutdown().await;
        drop(opened);
    }
}

// Covers: output that streams through the hand-over is neither lost nor
// doubled, also where a read or the hand-over cuts a character in two.
// Owner: process hand-over
#[cfg(unix)]
#[tokio::test]
async fn output_is_whole_across_the_hand_over() {
    let cases = [
        (
            "echo é1; touch ready; for i in {2..60000}; do echo \"é$i\"; done; until [ -e gate ]; do sleep 0.01; done; echo end",
            (1..=60_000).map(|i| format!("é{i}\n")).collect::<String>() + "end\n",
        ),
        (
            r"printf 'a\303'; touch ready; until [ -e gate ]; do sleep 0.01; done; printf '\251z'",
            "aéz".to_owned(),
        ),
    ];
    for (command, expected) in cases {
        let clock = Clock::hold();
        let shell = Shell::new(/*max_live*/ 16);
        let output = shell.hand_over(&clock, json!({"command": command})).await;
        let shown = rho_tools::parse_shell_content(output.content()).stdout;
        assert!(
            !shown.is_empty() && expected.starts_with(&shown),
            "{shown:?}"
        );

        clock.release();
        shell.open_gate();
        shell.next_news().await;
        let all = shell.poll(&process_id(&output), /*cursor*/ 0).await;
        assert_eq!((all.first_cursor, all.output_pending), (0, false));
        // Compared whole, but not printed: it is long.
        assert!(stdout(&all.chunks) == expected, "{command}");
    }
}

// Covers: the agent hears once that a handed-over command prints nothing,
// after it was silent for all of the limit, also when that delivery failed;
// a process it started itself is never told of.
// Owner: process hand-over
#[tokio::test]
async fn a_silent_command_is_told_of_once() {
    let clock = Clock::hold();
    let shell = Shell::new(/*max_live*/ 16);
    let own = shell.manager.start(
        TWO_PARTS.replace("ready", "own-ready"),
        shell.dir.path(),
        /*timeout*/ None,
    );
    own.await.unwrap();
    #[cfg(unix)]
    let command = "echo one; touch ready; until [ -e more ]; do sleep 0.01; done; echo more; until [ -e gate ]; do sleep 0.01; done";
    #[cfg(windows)]
    let command = "[Console]::Out.Write(\"one`n\"); New-Item ready | Out-Null; while (-not (Test-Path more)) { Start-Sleep -Milliseconds 10 }; [Console]::Out.Write(\"more`n\"); while (-not (Test-Path gate)) { Start-Sleep -Milliseconds 10 }";
    let output = shell.hand_over(&clock, json!({"command": command})).await;
    let id = process_id(&output);
    settle().await;

    clock.advance(SILENCE_LIMIT / 2).await;
    let printed = shell.manager.get(&id).unwrap().lock().unwrap().next;
    std::fs::write(shell.dir.path().join("more"), "").unwrap();
    // Output starts the time anew.
    while shell.manager.get(&id).unwrap().lock().unwrap().next == printed {
        tokio::task::yield_now().await;
    }
    settle().await;
    clock.advance(SILENCE_LIMIT / 2).await;
    settle().await;
    assert!(!shell.manager.has_pending_notification());

    let woken = shell.manager.notified_owned();
    clock.advance(SILENCE_LIMIT / 2).await;
    woken.await;
    assert!(shell.manager.has_task_result());
    // The notice woke the session, so output doesn't take it back.
    let record = shell.manager.get(&id).unwrap();
    push(
        &record,
        Stream::Stdout,
        b"late".to_vec(),
        &shell.manager.limits(),
    );
    let news = shell.manager.take_notifications();
    assert_eq!(
        news.iter()
            .map(|news| (news.process_id.as_str(), news.state))
            .collect::<Vec<_>>(),
        [(id.as_str(), State::Running)]
    );
    assert!(!shell.manager.has_task_result());
    shell.manager.restore_notifications(&news);
    let news = shell.manager.take_notifications();
    assert_eq!(news.len(), 1);
    shell.manager.delivered(&news);

    clock.advance(SILENCE_LIMIT * 3).await;
    settle().await;
    assert!(!shell.manager.has_pending_notification());

    clock.release();
    shell.open_gate();
    // Both wait for the gate, so either end may come first.
    let mut ended = Vec::new();
    while !ended.contains(&id) {
        for end in shell.next_news().await {
            assert_eq!(end.state, State::Exited);
            ended.push(end.process_id);
        }
    }
}

/// Lets every task act on what has happened.
async fn settle() {
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
}

// Covers: the end is told although a program that left the process group
// holds the output open, as the call itself would have returned.
// Owner: process hand-over
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_end_with_output_left_open_is_told() {
    let clock = Clock::hold();
    let shell = Shell::new(/*max_live*/ 16);
    // The program ends with the test's directory.
    let command =
        format!("setsid sh -c 'touch in; while [ -e in ]; do sleep 0.05; done' & {TWO_PARTS}");
    shell.hand_over(&clock, json!({"command": command})).await;
    clock.release();
    shell.open_gate();
    let news = shell.next_news().await;
    assert_eq!(
        (news[0].state, news[0].exit_code, news[0].output.as_str()),
        (State::Exited, Some(3), "one\ntwo\n")
    );
}

// Covers: a timeout still ends a handed-over command at the time the agent
// set, counted from its start, and one no longer than the hand-over ends it
// in its call.
// Owner: process hand-over
#[tokio::test]
async fn a_timeout_holds_across_the_hand_over() {
    let clock = Clock::hold();
    let shell = Shell::new(/*max_live*/ 16);
    let mut run = shell.start(json!({"command": TWO_PARTS, "timeout_seconds": 120}));
    shell.ready(&mut run).await;
    clock.advance(HAND_OVER_AFTER).await;
    let error = run.outcome().await.unwrap_err().to_string();
    assert!(error.contains("timed out after 120s"), "{error}");
    assert!(shell.manager.kept_summaries().is_empty());
    std::fs::remove_file(shell.dir.path().join("ready")).unwrap();

    let arguments = json!({"command": TWO_PARTS, "timeout_seconds": 150});
    let output = shell.hand_over(&clock, arguments).await;
    settle().await;
    clock.advance(Duration::from_secs(29)).await;
    settle().await;
    assert!(shell.manager.is_live(&process_id(&output)));
    clock.advance(Duration::from_secs(1)).await;
    clock.release();
    let news = shell.next_news().await;
    assert_eq!(news[0].state, State::TimedOut);
}

// Covers: a click reaches the whole live batch even before the first poll,
// but never a later command or a different session.
// Owner: process manager hand-over subscription
#[tokio::test]
async fn send_now_only_reaches_the_current_batch() {
    let session = ProcessManager::new(ProcessLimits::default());
    let other = ProcessManager::new(ProcessLimits::default());
    let first = session.hand_over_requested().unwrap();
    let second = session.hand_over_requested().unwrap();
    let unrelated = other.hand_over_requested().unwrap();
    assert!(session.request_hand_over());
    let later = session.hand_over_requested().unwrap();
    assert_eq!(first.now_or_never(), Some(()));
    assert_eq!(second.now_or_never(), Some(()));
    assert_eq!(later.now_or_never(), None);
    assert_eq!(unrelated.now_or_never(), None);
    assert!(!session.can_hand_over());
}

// Covers: a manual move neither resets a short timeout nor uses the automatic delay.
// Owner: process hand-over
#[tokio::test]
async fn send_now_keeps_the_original_short_deadline() {
    struct Delayed {
        manager: ProcessManager,
        pending: Arc<Mutex<Option<LongCommand>>>,
    }
    impl LongCommands for Delayed {
        fn hand_over_requested(
            &self,
        ) -> Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>> {
            self.manager.hand_over_requested()
        }

        fn take_over(&self, command: LongCommand) -> String {
            *self.pending.lock().unwrap() = Some(command);
            "pending".into()
        }
    }

    let clock = Clock::hold();
    let pending = Arc::new(Mutex::new(None));
    let shell = Shell::with_host(/*max_live*/ 16, ShellToolOptions::new(), |manager| {
        Arc::new(Delayed {
            manager: manager.clone(),
            pending: pending.clone(),
        })
    });
    assert!(!shell.manager.request_hand_over());
    let mut run = shell.start(json!({"command": TWO_PARTS, "timeout_seconds": 60}));
    shell.ready(&mut run).await;
    clock.advance(Duration::from_secs(20)).await;
    assert!(shell.manager.request_hand_over());
    let output = run.outcome().await.unwrap();
    assert!(!shell.manager.can_hand_over());
    let shown = rho_tools::parse_shell_content(output.content());
    assert!(shown.running && shown.duration_ms.is_some());
    // Adoption and scheduling use all but the last second of the budget.
    clock.advance(Duration::from_secs(39)).await;
    let command = pending.lock().unwrap().take().unwrap();
    let id = shell.manager.take_over(command);
    settle().await;
    assert!(shell.manager.is_live(&id));
    clock.advance(Duration::from_secs(1)).await;
    settle().await;
    clock.release();
    // A restarted timer would let the command exit normally instead.
    shell.open_gate();
    assert_eq!(shell.next_news().await[0].state, State::TimedOut);
}

// Covers: a command that expires during its handover callback is reported
// as running, or the timeout starts the callback a second time.
// Owner: shell handover at the deadline.
#[tokio::test]
async fn a_command_extension_cannot_extend_the_timeout_during_handover() {
    use rho_tools::{
        AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
    };
    #[derive(Clone)]
    struct Wait(Arc<tokio::sync::Notify>);
    impl CommandHooks for Wait {
        fn before(&self, input: CommandInput) -> CommandFuture<'_, CommandPlan> {
            Box::pin(std::future::ready(CommandPlan::new(
                input.text,
                Box::new(self.clone()),
            )))
        }
    }
    impl AfterCommand for Wait {
        fn after(&self, result: CommandResult) -> CommandFuture<'_, Vec<String>> {
            assert!(!result.failed && !result.finished, "expected only handover");
            self.0.notify_one();
            Box::pin(std::future::pending())
        }
    }
    for manual in [false, true] {
        let clock = Clock::hold();
        let entered = Arc::new(tokio::sync::Notify::new());
        let options = ShellToolOptions::new().command_hooks(Arc::new(Wait(entered.clone())));
        let shell = Shell::with_options(/*max_live*/ 16, options);
        let budget = if manual { 30 } else { 150 };
        let mut run = shell.start(json!({"command": TWO_PARTS, "timeout_seconds": budget}));
        shell.ready(&mut run).await;
        if manual {
            see_output(&clock, &mut run).await;
            assert!(shell.manager.request_hand_over());
        } else {
            clock.advance(HAND_OVER_AFTER).await;
        }
        let outcome = run.outcome();
        tokio::pin!(outcome);
        tokio::select! {
            () = entered.notified() => (),
            result = &mut outcome => panic!("handover did not wait for the callback: {result:?}"),
        }
        clock.advance(Duration::from_secs(30)).await;
        clock.release();
        assert!(outcome.await.unwrap_err().to_string().contains("timed out"));
        assert!(shell.manager.kept_summaries().is_empty());
    }
}

// Covers: a command handed over to the process manager loses its note or
// invokes the after callback a second time at completion.
// Owner: process hand-over
#[cfg(unix)]
#[tokio::test]
async fn a_command_extension_note_reaches_the_end_too() {
    for manual in [false, true] {
        let clock = Clock::hold();
        let home = tempfile::tempdir().unwrap();
        let hooks = crate::extensions::tests::hooks(
            home.path(),
            "def after_command(cmd, result):\n    if not result.finished:\n        return note('partial ' + result.id)\n",
        );
        let options = ShellToolOptions::new().command_hooks(hooks);
        let shell = Shell::with_options(/*max_live*/ 16, options);

        let arguments = json!({"command": TWO_PARTS});
        let output = if manual {
            let mut run = shell.start(arguments);
            shell.ready(&mut run).await;
            see_output(&clock, &mut run).await;
            assert!(shell.manager.request_hand_over());
            run.outcome().await.unwrap()
        } else {
            shell.hand_over(&clock, arguments).await
        };
        let (note, _) = output.content().split_once('\n').unwrap();
        assert!(note.starts_with("[partial "), "{note}");
        clock.release();
        shell.open_gate();
        let news = shell.next_news().await;
        let end = shell.poll(&process_id(&output), /*cursor*/ 0).await;
        for text in [
            output.content().to_owned(),
            super::super::notification_prompt(&news),
            super::super::output::format_snapshot(&end),
        ] {
            assert_eq!(text.matches(note).count(), 1, "{text}");
        }
    }
}

// Covers: a script can't take a command that still runs for a finished one,
// and gets its id, as the tool's schema says.
// Owner: codemode, at the hand-over
#[tokio::test]
async fn a_script_sees_that_its_command_still_runs() {
    let clock = Clock::hold();
    let shell = Shell::new(/*max_live*/ 16);
    let script = format!(
        "result = {{\"output\": call_tool(\"{SHELL}\", {}), \"schema\": describe_tool(\"{SHELL}\")[\"returns\"]}}",
        json!({"command": TWO_PARTS})
    );
    let mut run = shell
        .host
        .start(ToolHostCall::new(
            CODEMODE_TOOL_NAME,
            json!({"script": script}),
        ))
        .unwrap();
    shell.ready(&mut run).await;
    assert!(shell.manager.request_hand_over());
    clock.release();
    let output = run.outcome().await.unwrap();
    let returned = &output.structured_content().unwrap()["return_value"];
    let result = &returned["output"];
    let id = shell.manager.live_summaries()[0].process_id.clone();
    assert_eq!(
        (
            &result["is_error"],
            &result["data"]["state"],
            &result["data"]["process_id"]
        ),
        (&json!(true), &json!("running"), &json!(id))
    );
    jsonschema::validator_for(&returned["schema"])
        .unwrap()
        .validate(&result["data"])
        .unwrap();
    shell.manager.shutdown().await;
}

// Covers: ending a handed-over command leaves running what `timeout` or job
// control had moved to another process group before the hand-over, also when it
// ignores the SIGTERM that ends its shell, or ends a job that took a session of
// its own.
// Owner: process hand-over
#[cfg(target_os = "linux")]
#[tokio::test]
async fn ending_a_handed_over_command_ends_what_moved_to_another_group() {
    use rho_tui_pty::process_is_running;

    let command = "setsid sh -c 'echo $$ > session; exec sleep 1000' > /dev/null 2>&1 &
        set -m; sh -c 'echo $$ > job; exec sleep 1000' & set +m
        until [ -s session ] && [ -s job ]; do sleep 0.01; done
        timeout 1000 sh -c 'trap \"\" TERM; echo $$ > timed; echo one; touch ready; exec sleep 1000'
        true";
    for action in ["stop", "shutdown"] {
        let clock = Clock::hold();
        let shell = Shell::new(/*max_live*/ 16);
        let output = shell.hand_over(&clock, json!({"command": command})).await;
        clock.release();
        let [session, job, timed] = ["session", "job", "timed"].map(|file| {
            let pid = std::fs::read_to_string(shell.dir.path().join(file)).unwrap();
            pid.trim().parse().unwrap()
        });

        match action {
            "stop" => {
                let id = process_id(&output);
                shell.manager.stop(&id, Duration::ZERO).await.unwrap();
            }
            _ => shell.manager.shutdown().await,
        }

        let ended = tokio::time::timeout(TRIPWIRE, async {
            while process_is_running(job) || process_is_running(timed) {
                tokio::task::yield_now().await;
            }
        });
        let left = (ended.await.is_ok(), process_is_running(session));
        rho_tools::process_tree::signal(&[session, job, timed], libc::SIGKILL);
        assert_eq!(left, (true, true), "{action}");
    }
}
