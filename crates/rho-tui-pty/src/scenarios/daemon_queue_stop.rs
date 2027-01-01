//! Stop puts the first message that waits in the message box, and no crash on
//! the way loses it or runs it twice.

use anyhow::{ensure, Result};

use super::{
    assert_helpers::wait_for_composer,
    config,
    daemon_leave::kill_once_saved,
    daemon_queue::{ensure_answers, queue, wait_for_list, HELD, RUNS_ON},
    daemon_resume::write_daemon_config,
    status_clicks::PNG_4X4,
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{
    artifacts::ArtifactWriter,
    daemon::relay::{CatchAt, Relay},
    env::{IsolatedHome, RhoLaunchPlan},
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, ScenarioOutcome, ScenarioRunner},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "daemon_queue_stop",
    "Take the first queued message back on Stop, across a second Stop and crashes",
    DEFAULT_SIZE,
    &[],
    /*smoke*/ false,
);

const EMPTY_BOX: &str = "Type a message";
const IMAGE: &str = "[image 1: image/png 75 B]";

/// Who dies while the first message is on its way.
#[derive(Clone, Copy, Debug)]
enum Killed {
    Daemon,
    Tui,
}

struct Sandbox<'a> {
    runner: &'a ScenarioRunner,
    home: IsolatedHome,
    plan: RhoLaunchPlan,
}

impl<'a> Sandbox<'a> {
    fn new(runner: &'a ScenarioRunner) -> Result<Self> {
        let home = IsolatedHome::new()?;
        write_daemon_config(&home)?;
        let plan = RhoLaunchPlan::matrix(&runner.binary, &home, DEFAULT_SIZE)
            .with_env("OPENAI_API_KEY", "sk-test-matrix");
        Ok(Self { runner, home, plan })
    }

    fn spawn(&self, plan: &RhoLaunchPlan) -> Result<PtyHarness> {
        let mut harness = PtyHarness::spawn_named(plan, SCENARIO.id)?;
        harness.enable_timing(self.runner.record_timing);
        if let Some(root) = &self.runner.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }
        Ok(harness)
    }

    /// A TUI whose new session runs a turn until it is stopped.
    fn start_turn(&self) -> Result<PtyHarness> {
        let mut harness = self.spawn(&self.plan)?;
        harness.wait_for_text("gpt-5.5", STARTUP)?;
        harness.submit_text("fixture gated reply")?;
        harness.wait_for_text("reply waiting for release", STREAM)?;
        Ok(harness)
    }

    /// Another TUI on that session.
    fn resume(&self) -> Result<PtyHarness> {
        let (session, _) = config::find_latest_session(&self.home)?;
        self.spawn(&self.plan.clone().with_arg("--resume").with_arg(&session))
    }
}

// Covers: Stop gives back only some of the messages the turn did not read,
// or not those another terminal sent, in another order, over what was typed,
// or with the queued one, or runs them; a queued image is lost on its way back; what the person sends
// instead does not run first; both terminals that stop a turn get the first
// message, or one of them gets the second; with the daemon or the TUI killed
// before or after the daemon took the message off its list, that message is
// gone, runs twice, or runs after the second; one whose answer never came
// runs as it was as well, once the person changed and sent it, also in a
// terminal opened since.
// Owner: interactive TUI as a daemon client
pub(super) fn run(runner: &ScenarioRunner) -> Result<ScenarioOutcome> {
    let sandbox = Sandbox::new(runner)?;
    std::fs::write(sandbox.home.workspace.join("queued.png"), PNG_4X4)?;
    let mut harness = sandbox.start_turn()?;
    let result = (|| -> Result<()> {
        stop_with_messages_for_the_turn(runner)?;
        stop_and_send_another(&sandbox, &mut harness)?;
        stop_in_two_terminals(&sandbox, &mut harness)?;
        for killed in [Killed::Daemon, Killed::Tui] {
            for at in [CatchAt::Request, CatchAt::Answer] {
                crash(runner, killed, at).map_err(|error| {
                    error.context(format!("killed the {killed:?}, caught the {at:?}"))
                })?;
            }
        }
        for reopened in [false, true] {
            crash_while_queueing(runner, reopened)
                .map_err(|error| error.context(format!("reopened: {reopened}")))?;
        }
        Ok(())
    })();

    if harness.is_running() {
        let _ = harness.kill();
    }
    Ok(ScenarioOutcome {
        id: SCENARIO.id.into(),
        passed: result.is_ok(),
        message: result
            .err()
            .map(|error| format!("{error:#}"))
            .unwrap_or_default(),
        timing: harness.timing().clone(),
        artifact_dir: runner.artifact_root.clone(),
    })
}

/// Stops the turn with two messages it has yet to read, one from each of two
/// terminals, a queued one, and a text in the message box.
fn stop_with_messages_for_the_turn(runner: &ScenarioRunner) -> Result<()> {
    let sandbox = Sandbox::new(runner)?;
    let harness = &mut sandbox.start_turn()?;
    harness.set_phase("messages_for_the_turn_come_back");
    let mut other = sandbox.resume()?;
    other.wait_for_text("reply waiting for release", STREAM)?;
    other.submit_text("unread there")?;
    harness.wait_for_text("unread there", SETTLE)?;
    other.kill()?;
    harness.submit_text("unread here")?;
    harness.wait_for_text("2 steers", SETTLE)?;
    queue(harness, 1, "hello later")?;
    harness.type_text("typed since")?;
    wait_for_composer(harness, "typed since")?;
    harness.settle_plain_text_input();
    harness.stop_turn()?;
    wait_for_list(harness, HELD, &["hello later"])?;
    harness.wait_for_screen("both above what was typed", SETTLE, |screen| {
        let rows = screen.rows_text();
        let row = |text: &str| rows.iter().rposition(|row| row.contains(text));
        let [there, here, typed] = ["unread there", "unread here", "typed since"].map(row);
        there.is_some() && there < here && here < typed
    })?;

    // Cleared, they are gone, and do not run with what waited.
    harness.inject_key(&Key::Ctrl('c'))?;
    harness.wait_for_text(EMPTY_BOX, SETTLE)?;
    harness.submit_text("next")?;
    harness.wait_for_text("fixture response: hello later", STREAM)?;
    ensure_answers(harness, &["next", "hello later"])?;
    harness.kill()
}

/// Stops the turn with an image and a text waiting, and sends something else
/// than the image, so that the next turn runs before the text.
fn stop_and_send_another(sandbox: &Sandbox, harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("an_image_comes_back");
    let image = sandbox.home.workspace.join("queued.png");
    harness.paste(&image.to_string_lossy())?;
    harness.wait_for_text(IMAGE, SETTLE)?;
    queue(harness, 1, "hello picture")?;
    harness.wait_for_text_gone(IMAGE, SETTLE)?;
    queue(harness, 2, "hello first")?;
    queue(harness, 3, "hello second")?;
    harness.stop_turn()?;
    let left = ["hello first", "hello second"];
    wait_for_list(harness, HELD, &left)?;
    wait_for_composer(harness, "hello picture")?;
    harness.wait_for_text(IMAGE, SETTLE)?;

    harness.set_phase("send_something_else");
    harness.inject_key(&Key::Ctrl('c'))?;
    harness.wait_for_text(EMPTY_BOX, SETTLE)?;
    harness.submit_text("fixture gated reply")?;
    wait_for_list(harness, RUNS_ON, &left)
}

/// Stops the turn, with two messages waiting, in two terminals at once.
fn stop_in_two_terminals(sandbox: &Sandbox, harness: &mut PtyHarness) -> Result<()> {
    harness.set_phase("stop_in_two_terminals");
    let mut other = sandbox.resume()?;
    wait_for_list(&mut other, RUNS_ON, &["hello first", "hello second"])?;
    harness.arm_stop()?;
    other.arm_stop()?;
    harness.inject_key(&Key::Esc)?;
    other.inject_key(&Key::Esc)?;
    wait_for_list(harness, HELD, &["hello second"])?;
    wait_for_list(&mut other, HELD, &["hello second"])?;
    let [here, there] = [&*harness, &other].map(|harness| {
        let screen = harness.screen();
        let row = usize::from(screen.cursor().0);
        screen.rows_text()[row].contains("hello first")
    });
    ensure!(
        here != there,
        "one terminal gets the message, not {here} and {there}:\n{}\n{}",
        harness.screen().debug_dump(),
        other.screen().debug_dump()
    );
    let (winner, loser) = if here {
        (harness, &mut other)
    } else {
        (&mut other, harness)
    };
    loser.wait_for_text(EMPTY_BOX, SETTLE)?;
    winner.inject_key(&Key::Enter)?;
    winner.wait_for_text("fixture response: hello second", STREAM)?;
    ensure_answers(winner, &["hello first", "hello second"])?;
    winner.kill()?;
    loser.kill()
}

/// Kills the daemon once it has a queued message and before the TUI knows,
/// then changes the message, which came back, and sends it, from another TUI
/// if `reopened`.
fn crash_while_queueing(runner: &ScenarioRunner, reopened: bool) -> Result<()> {
    let sandbox = Sandbox::new(runner)?;
    let mut harness = sandbox.start_turn()?;
    harness.submit_text("/exit")?;
    let code = harness.wait_for_exit(STARTUP)?;
    ensure!(code == 0, "the TUI exited with code {code}");

    let relay = Relay::catch(&sandbox.home, "rho/session/prompt", CatchAt::Answer)?;
    let mut harness = sandbox.resume()?;
    harness.set_phase("crash_while_queueing");
    harness.wait_for_text("reply waiting for release", STREAM)?;
    harness.type_text("hello first")?;
    wait_for_composer(&mut harness, "hello first")?;
    harness.settle_plain_text_input();
    harness.inject_key(&Key::AltEnter)?;
    relay.wait_until_caught(STREAM.duration)?;
    sandbox.home.kill_daemon()?;
    harness.wait_for_text("could not send the prompt", STREAM)?;
    wait_for_composer(&mut harness, "hello first")?;
    if reopened {
        // Its text was on disk before it was sent; its key was not.
        kill_once_saved(&mut harness, &sandbox.home, r#""unanswered":[""#)?;
        harness = sandbox.resume()?;
        wait_for_list(&mut harness, HELD, &["hello first"])?;
        wait_for_composer(&mut harness, "hello first")?;
    }
    harness.type_text(" changed")?;
    wait_for_composer(&mut harness, "hello first changed")?;
    harness.settle_plain_text_input();
    harness.inject_key(&Key::Enter)?;
    harness.wait_for_turn_end("fixture response: hello first changed", STREAM)?;
    harness.wait_for_text_gone(HELD, SETTLE)?;
    ensure_answers(&harness, &["hello first changed"])?;
    let code = harness.quit_with_exit_command()?;
    ensure!(code == 0, "the TUI exited with code {code}");
    Ok(())
}

/// Stops a turn in a sandbox of its own, and kills `killed` with the relay
/// holding the removal of the first message, or its answer, back.
fn crash(runner: &ScenarioRunner, killed: Killed, at: CatchAt) -> Result<()> {
    let sandbox = Sandbox::new(runner)?;
    let mut harness = sandbox.start_turn()?;
    queue(&mut harness, 1, "hello first")?;
    queue(&mut harness, 2, "hello second")?;
    // Unlike quit_with_exit_command, leave the running composer alone.
    harness.submit_text("/exit")?;
    let code = harness.wait_for_exit(STARTUP)?;
    ensure!(code == 0, "the TUI exited with code {code}");

    let relay = Relay::catch(&sandbox.home, "rho/session/queue/remove", at)?;
    let mut harness = sandbox.resume()?;
    wait_for_list(&mut harness, RUNS_ON, &["hello first", "hello second"])?;
    harness.stop_turn()?;
    relay.wait_until_caught(STREAM.duration).map_err(|error| {
        harness.pump(SETTLE.duration);
        error.context(harness.screen().debug_dump())
    })?;
    match killed {
        Killed::Daemon => sandbox.home.kill_daemon()?,
        Killed::Tui => {
            harness.kill()?;
            harness = sandbox.resume()?;
            wait_for_list(&mut harness, HELD, &["hello second"])?;
        }
    }
    wait_for_composer(&mut harness, "hello first")?;
    harness.inject_key(&Key::Enter)?;
    if matches!((killed, at), (Killed::Daemon, CatchAt::Answer)) {
        // The new daemon has no such message, so the person decides.
        harness.wait_for_text("that message is no longer in the queue", STREAM)?;
        wait_for_composer(&mut harness, "hello first")?;
        harness.inject_key(&Key::Enter)?;
    }
    harness.wait_for_text("fixture response: hello second", STREAM)?;
    ensure_answers(&harness, &["hello first", "hello second"])?;
    harness.wait_for_text(EMPTY_BOX, SETTLE)?;
    let code = harness.quit_with_exit_command()?;
    ensure!(code == 0, "the TUI exited with code {code}");
    Ok(())
}
