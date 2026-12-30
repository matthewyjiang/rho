use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    PermissionMode, SessionId, Trigger, TriggerHold, TriggerRunAnswer, TriggerTarget,
};
use tempfile::TempDir;

use super::{
    super::test_support::{triggers_in, triggers_under, UNKNOWN},
    super::{RunBatch, TriggerInbox},
    By, Refused, RunTurn, Triggers,
};
use crate::caller_context::{CallerContext, Scope};
use rho_other_agents::{grant_limits::ModeCap, permission::PermissionMode as Mode};

/// A daemon whose one session works in its folder and is idle.
struct Daemon(TempDir);

impl Daemon {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn start(&self) -> Triggers {
        triggers_in(self.0.path())
    }

    fn state_file(&self) -> PathBuf {
        self.0.path().join("triggers.json")
    }
}

fn home() -> SessionId {
    SessionId::new("home")
}

fn trigger(check: Option<&str>) -> Trigger {
    let target = TriggerTarget::Session { session: home() };
    let mut trigger = Trigger::new("ci", "Look at it.", target);
    trigger.check = check.map(str::to_owned);
    trigger
}

fn started() -> Result<TriggerRunAnswer, Refused> {
    Ok(TriggerRunAnswer::Started { session: home() })
}

// Covers: a broken check saved to fail unseen, or what it printed when it was
// added sent as news
// Owner: service
#[tokio::test]
async fn a_new_check_runs_first_and_its_lines_count_as_seen() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    let broken = triggers.save(trigger(Some("exit 1")), By::Person).await;
    assert!(matches!(broken, Err(Refused::Check(_))), "{broken:?}");
    assert_eq!(triggers.list().triggers, []);

    let lines = daemon.0.path().join("lines");
    std::fs::write(&lines, "one\n").unwrap();
    // `cat` is an alias of PowerShell's too.
    let saved = triggers.save(trigger(Some("cat lines")), By::Person).await;
    assert_eq!(saved.unwrap().unwrap().trim_end(), "one");
    let quiet = std::fs::metadata(daemon.state_file()).unwrap().modified();
    let run = triggers.run("ci", None).await;
    assert_eq!(run, Ok(TriggerRunAnswer::NothingNew));
    let after = std::fs::metadata(daemon.state_file()).unwrap().modified();
    assert_eq!(
        after.unwrap(),
        quiet.unwrap(),
        "a quiet check wrote the file"
    );

    std::fs::write(&lines, "one\ntwo\n").unwrap();
    assert_eq!(triggers.run("ci", None).await, started());
}

// Covers: a run lost, or delivered again, when Rho stops
// Owner: service
#[tokio::test]
async fn a_run_survives_restarts_until_a_turn_read_it() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    triggers.save(trigger(None), By::Person).await.unwrap();
    assert_eq!(triggers.run("ci", Some("from a person")).await, started());
    drop(triggers.inbox(home()).take());

    let inbox = daemon.start().inbox(home());
    let mut runs = inbox.take();
    assert!(runs.prompt().contains("from a person"));
    inbox.commit(&mut runs);
    inbox.conversation_saved();

    assert!(!daemon.start().inbox(home()).has_runs());
}

// Covers: a run lost when Rho is killed after a turn read it and before its
// session is saved with it; and one told again after that save, when the turn
// went on to it, or ended, before the run counted as read
// Owner: service
#[tokio::test]
async fn a_run_leaves_the_file_once_its_session_is_saved_with_it() {
    type Step = fn(&TriggerInbox, &mut RunBatch);
    let commit = |inbox: &TriggerInbox, runs: &mut RunBatch| inbox.commit(runs);
    let save = |inbox: &TriggerInbox, _: &mut RunBatch| inbox.conversation_saved();
    let end = |inbox: &TriggerInbox, _: &mut RunBatch| inbox.turn_ended(&RunTurn::Done);
    let steps: [[Step; 2]; 3] = [[commit, save], [save, commit], [commit, end]];
    for (at, [first, second]) in steps.into_iter().enumerate() {
        let daemon = Daemon::new();
        let triggers = daemon.start();
        triggers.save(trigger(None), By::Person).await.unwrap();
        assert_eq!(triggers.run("ci", None).await, started());
        let inbox = triggers.inbox(home());
        let mut runs = inbox.take();
        inbox.offered(&runs);
        first(&inbox, &mut runs);
        assert!(daemon.start().inbox(home()).has_runs(), "lost in {at}");
        second(&inbox, &mut runs);
        assert!(!daemon.start().inbox(home()).has_runs(), "again in {at}");
    }
}

// Covers: a trigger whose session is gone running its check, or opening
// sessions, without the limits that session had
// Owner: service
#[tokio::test]
async fn a_trigger_of_a_session_no_one_knows_loses_no_limit() {
    let daemon = Daemon::new();
    let check = trigger(Some("echo ran > ran"));
    let saved = daemon.start().save(check, By::Agent(&home())).await;
    saved.unwrap();
    std::fs::remove_file(daemon.0.path().join("ran")).unwrap();
    let state = std::fs::read_to_string(daemon.state_file()).unwrap();
    let added_by = |session: &str| format!(r#""added_by":"{session}""#);
    let of_unknown = state.replace(&added_by("home"), &added_by(UNKNOWN));
    assert_ne!(of_unknown, state);
    std::fs::write(daemon.state_file(), of_unknown).unwrap();

    let triggers = daemon.start();
    let ran = triggers.run("ci", None).await;
    assert!(matches!(ran, Err(Refused::Check(_))), "{ran:?}");
    assert!(!daemon.0.path().join("ran").exists());
    let limit = triggers.mode_limit(Some(&SessionId::new(UNKNOWN)), /*max_mode*/ None);
    assert_eq!(limit, Some(ModeCap::STRICTEST));
}

// Covers: a mode a newer Rho saved costing every trigger, or read as no limit
// Owner: service
#[tokio::test]
async fn a_mode_this_rho_does_not_know_is_the_strictest() {
    let daemon = Daemon::new();
    let saved = daemon.start().save(trigger(None), By::Agent(&home())).await;
    saved.unwrap();
    let state = std::fs::read_to_string(daemon.state_file()).unwrap();
    let newer = state.replace(r#""max_mode":"supervised""#, r#""max_mode":"newer""#);
    assert_ne!(newer, state);
    std::fs::write(daemon.state_file(), newer).unwrap();
    let mode = daemon.start().book().max_mode("ci");
    assert_eq!(mode, Some(ModeCap::STRICTEST));
}

// Covers: an agent's trigger opening sessions more permissive than its own or
// than its grant allows, which then never open; a person's held to that, or
// one with an agent that isn't there saved
// Owner: service
#[tokio::test]
async fn an_agent_names_no_looser_mode_and_no_one_an_unknown_agent() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    let in_plan = CallerContext {
        scope: Scope {
            max_mode: Some(ModeCap(Mode::Plan)),
            ..Scope::FULL
        },
        ..CallerContext::ROOT
    };
    let capped = triggers_under(daemon.0.path(), in_plan);
    // In Supervised, as every session here.
    let home = home();
    let looser = |session, asked| Err(Refused::LooserMode { session, asked });
    let unknown = || Err(Refused::Agent("no such agent".into()));
    for (triggers, by, mode, agent, expected) in [
        (
            &triggers,
            By::Agent(&home),
            Mode::Bypass,
            None,
            looser(Mode::Supervised, Mode::Bypass),
        ),
        (
            &capped,
            By::Agent(&home),
            Mode::Supervised,
            None,
            looser(Mode::Plan, Mode::Supervised),
        ),
        (
            &triggers,
            By::Agent(&home),
            Mode::Supervised,
            Some("reviewer"),
            Ok(None),
        ),
        (&triggers, By::Agent(&home), Mode::Plan, None, Ok(None)),
        (
            &triggers,
            By::Person,
            Mode::Bypass,
            Some("reviewer"),
            Ok(None),
        ),
        (&triggers, By::Person, Mode::Plan, Some("gone"), unknown()),
    ] {
        let target = TriggerTarget::Workspace {
            path: rho_other_agents::paths::canonicalize(daemon.0.path()).unwrap(),
        };
        let mut trigger = Trigger::new("ci", "Look at it.", target);
        trigger.permission_mode = Some(mode.into());
        trigger.agent = agent.map(str::to_owned);
        let saved = triggers.save(trigger, by).await;
        assert_eq!(saved, expected, "{by:?} {mode:?} {agent:?}");
    }
}

// Covers: a trigger's own mode that a newer Rho saved costing every trigger
// Owner: service
#[tokio::test]
async fn a_trigger_in_a_mode_this_rho_does_not_know_stays_listed() {
    let daemon = Daemon::new();
    let target = TriggerTarget::Workspace {
        path: daemon.0.path().to_path_buf(),
    };
    let mut in_plan = Trigger::new("in-plan", "Look at it.", target);
    in_plan.permission_mode = Some(PermissionMode::Plan);
    let triggers = daemon.start();
    triggers.save(in_plan, By::Person).await.unwrap();
    triggers.save(trigger(None), By::Person).await.unwrap();
    let state = std::fs::read_to_string(daemon.state_file()).unwrap();
    let newer = state.replace(
        r#""permission_mode":"plan""#,
        r#""permission_mode":"newer""#,
    );
    assert_ne!(newer, state);
    std::fs::write(daemon.state_file(), newer).unwrap();
    let listed = daemon.start().list().triggers.into_iter();
    let modes: Vec<_> = listed
        .map(|listed| (listed.trigger.name, listed.trigger.permission_mode))
        .collect();
    let unknown = Some(PermissionMode::Unknown);
    assert_eq!(modes, [("ci".into(), None), ("in-plan".into(), unknown)]);
}

// Covers: a trigger's run waking every session, which starts again a turn that
// failed to take its own result
// Owner: service
#[tokio::test]
async fn a_run_wakes_only_its_own_session() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    triggers.save(trigger(None), By::Person).await.unwrap();
    let mut own = Box::pin(triggers.inbox(home()).arrived_owned());
    let mut other = Box::pin(triggers.inbox(SessionId::new("other")).arrived_owned());
    assert_eq!(triggers.run("ci", None).await, started());
    assert!(futures_util::poll!(&mut own).is_ready());
    assert!(futures_util::poll!(&mut other).is_pending());
}

// Covers: a problem told again after a restart as what was told is not saved
// first, by a check that failed or as Rho starts with a run given up
// Owner: service
#[tokio::test]
async fn what_was_told_is_saved_before_a_hook_hears_it() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    triggers.save(trigger(None), By::Person).await.unwrap();
    let change_saved = |change: fn(&mut serde_json::Value)| {
        let saved = std::fs::read(daemon.state_file()).unwrap();
        let mut state: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        change(&mut state["triggers"][0]);
        std::fs::write(daemon.state_file(), state.to_string()).unwrap();
    };
    // A check that fails can't be added, only fail later.
    change_saved(|saved| saved["trigger"]["check"] = "exit 1".into());
    for told in [1, 0] {
        let triggers = daemon.start();
        let failed = triggers.run("ci", None).await;
        assert!(matches!(failed, Err(Refused::Check(_))), "{failed:?}");
        assert_eq!(triggers.take_held().len(), told);
    }

    // It was handed over three times, and Rho stopped each time.
    change_saved(|saved| saved["pending"] = serde_json::json!({"text": "one", "tries": 3}));
    let starts = || {
        let triggers = daemon.start();
        triggers.look();
        triggers.take_held()
    };
    let told = starts();
    assert!(
        matches!(&told[..], [told] if matches!(told.held, TriggerHold::NotOpened { .. })),
        "{told:?}"
    );
    assert_eq!(starts(), []);
}

/// Longer than any of this takes on a slow machine, so a hang fails.
const HANG: std::time::Duration = std::time::Duration::from_secs(60);

// Covers: every session waiting for the disk at its next step while what a
// message changed in one is saved
// Owner: service
#[test]
fn a_slow_save_holds_up_no_other_session() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    let (begins, release) = triggers.hold_next_save();
    let saver = triggers.clone();
    let saving = std::thread::spawn(move || saver.reads_triggered(&home()));
    begins.recv_timeout(HANG).unwrap();

    let (done, others) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let other = SessionId::new("other");
        triggers.spoke(By::Person, &other);
        let taken = triggers.inbox(other.clone()).take().is_empty();
        triggers.turn_ended(&other, &RunTurn::UnderWay);
        let _ = done.send(taken);
    });
    let others = others.recv_timeout(HANG);
    drop(release);
    saving.join().unwrap();
    assert_eq!(others, Ok(true), "another session waited for the disk");
}

// Covers: what happens while a change is saved undone by that change, in memory
// or in the file
// Owner: service
#[tokio::test]
async fn a_change_keeps_what_happened_during_its_save() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    triggers.save(trigger(None), By::Person).await.unwrap();
    let (begins, release) = triggers.hold_next_save();
    let pausing = triggers.clone();
    let paused = std::thread::spawn(move || pausing.pause("ci", /*paused*/ true, By::Person));
    begins.recv_timeout(HANG).unwrap();
    triggers.book().reads_triggered(&home());
    drop(release);
    assert_eq!(paused.join().unwrap(), Ok(()));

    for triggers in [triggers, daemon.start()] {
        let paused = triggers.get("ci").unwrap().trigger.paused;
        assert_eq!((paused, triggers.is_triggered(&home())), (true, true));
    }
}

// Covers: a session's agent free to add triggers after a restart, though a
// message a trigger's run led to was read there, as the mark was in memory only
// Owner: service
#[tokio::test]
async fn a_second_message_does_not_go_by_a_mark_that_is_not_saved() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    // The first message's save fails.
    std::fs::create_dir(daemon.state_file()).unwrap();
    triggers.reads_triggered(&home());
    std::fs::remove_dir(daemon.state_file()).unwrap();

    triggers.reads_triggered(&home());
    let added = daemon.start().save(trigger(None), By::Agent(&home())).await;
    assert_eq!(added, Err(Refused::Triggered));
}

// Covers: a run lost, or told more than three times, when Rho is killed while
// it is in memory and not yet in the file
// Owner: service
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_found_but_not_saved_is_found_again_after_a_kill() {
    let daemon = Daemon::new();
    let lines = daemon.0.path().join("lines");
    std::fs::write(&lines, "").unwrap();
    let triggers = daemon.start();
    let saved = triggers.save(trigger(Some("cat lines")), By::Person).await;
    saved.unwrap();
    std::fs::write(&lines, "one\n").unwrap();

    let (begins, release) = triggers.hold_next_save();
    let running = triggers.clone();
    let run = tokio::spawn(async move { running.run("ci", None).await });
    let begun = tokio::task::spawn_blocking(move || begins.recv_timeout(HANG));
    begun.await.unwrap().unwrap();
    let killed = Daemon::new();
    std::fs::copy(daemon.state_file(), killed.state_file()).unwrap();
    drop(release);
    assert_eq!(run.await.unwrap(), started());

    let restarted = killed.start();
    assert!(!restarted.inbox(home()).has_runs());
    assert_eq!(restarted.run("ci", None).await, started());
    let told: Vec<_> = (0..4)
        .map(|_| killed.start().inbox(home()).take().prompt())
        .map(|prompt| prompt.contains("one"))
        .collect();
    assert_eq!(told, [true, true, true, false]);
}

// Covers: a state file this Rho can't read overwritten with nothing, or shown
// as no triggers
// Owner: service
#[tokio::test]
async fn an_unreadable_state_file_is_left_alone() {
    let daemon = Daemon::new();
    let base = serde_json::json!({"version":2,"requires":["trigger_limits"],"saved_at":std::time::SystemTime::now(),"triggers":[]});
    let mut missing = base.clone();
    missing.as_object_mut().unwrap().remove("requires");
    let mut empty = base.clone();
    empty["requires"] = serde_json::json!([]);
    let mut newer = base.clone();
    newer["requires"] = serde_json::json!(["trigger_limits", "future_requirement"]);
    let mut unknown = base;
    unknown["triggers"] = serde_json::json!([{"trigger":trigger(None),"folder":"/work","since":1,"seen":[],"runs":[]}]);
    unknown["triggers"][0]["trigger"]["when"] = serde_json::json!({"kind":"future","at":123});
    for file in [
        serde_json::json!({"version":99,"triggers":[]}),
        missing,
        empty,
        newer,
        unknown,
    ] {
        let bytes = serde_json::to_vec(&file).unwrap();
        std::fs::write(daemon.state_file(), &bytes).unwrap();
        let triggers = daemon.start();
        let saved = triggers.save(trigger(None), By::Person).await;
        assert!(matches!(saved, Err(Refused::Unreadable(_))), "{saved:?}");
        let ran = triggers.run("ci", None).await;
        assert!(matches!(ran, Err(Refused::Unreadable(_))), "{ran:?}");
        assert!(triggers.follow().is_err(), "it looks like no triggers");
        assert_eq!(std::fs::read(daemon.state_file()).unwrap(), bytes);
    }
}

// Covers: an older daemon running a paused workspace trigger without its
// ceiling after restart, or staying locked out after the last limit goes.
// Owner: service
#[test]
fn existing_workspace_limits_are_protected_before_any_edit() {
    use serde_json::{json, Value};
    let daemon = Daemon::new();
    let read =
        || serde_json::from_slice::<Value>(&std::fs::read(daemon.state_file()).unwrap()).unwrap();
    for (agent, mode, added_by, limit) in [
        (None, None, Some(home()), None),
        (None, None, Some(home()), Some(PermissionMode::Supervised)),
        (Some("critic"), None, None, None),
        (None, Some(PermissionMode::Plan), None, None),
    ] {
        let mut spec = trigger(None);
        spec.target = TriggerTarget::Workspace {
            path: "/work".into(),
        };
        spec.paused = true;
        spec.agent = agent.map(str::to_owned);
        spec.permission_mode = mode;
        let file = json!({"version":1,"triggers":[{
            "trigger":spec,"folder":"/work","since":1,"seen":[],"runs":[],
            "added_by":added_by,"max_mode":limit
        }]});
        std::fs::write(daemon.state_file(), file.to_string()).unwrap();
        let triggers = daemon.start();
        let protected = read();
        assert_eq!(protected["version"], 2);
        assert_eq!(protected["requires"], json!(["trigger_limits"]));
        triggers.remove("ci").unwrap();
        assert_eq!(read(), json!({"version":1,"triggers":[]}));
    }
}

/// [`trigger`], once in an hour.
fn once() -> Trigger {
    let mut once = trigger(None);
    once.when = Some(rho_protocol::TriggerTime::Once {
        at: Some(super::unix_now_secs() + 3600),
        every_seconds: None,
    });
    once
}

// Covers: a one-time run lost when its turn or Rho stops before reading it,
// or sent again after; its trigger outliving it, or taking along the one that
// replaced it; whoever ran it by hand told that there is none; and its
// session's agent free to add triggers
// Owner: service
#[tokio::test]
async fn a_one_time_trigger_ends_once_a_turn_read_its_run() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    triggers.save(once(), By::Person).await.unwrap();
    assert_eq!(triggers.run("ci", Some("first")).await, started());
    let inbox = triggers.inbox(home());
    inbox.restore(&mut inbox.take());
    assert!(inbox.take().prompt().contains("first"));

    let triggers = daemon.start();
    let inbox = triggers.inbox(home());
    let mut runs = inbox.take();
    assert!(runs.prompt().contains("first"));
    inbox.commit(&mut runs);
    inbox.conversation_saved();
    let heard = triggers.session_of_run("ci", /*since*/ 0, /*busy*/ false);
    assert_eq!(heard.await, started());
    let triggers = daemon.start();
    assert_eq!(triggers.list().triggers, []);
    assert_eq!(
        triggers.save(trigger(None), By::Agent(&home())).await,
        Err(Refused::Triggered)
    );

    triggers.save(once(), By::Person).await.unwrap();
    triggers.run("ci", None).await.unwrap();
    let inbox = triggers.inbox(home());
    let mut of_replaced = inbox.take();
    triggers.save(once(), By::Person).await.unwrap();
    inbox.commit(&mut of_replaced);
    inbox.conversation_saved();
    assert!(triggers.get("ci").is_ok());
}

// Covers: a one-time run that Rho 3.36 delivered and kept as claimed sent
// again, or making its file unreadable
// Owner: service
#[tokio::test]
async fn a_claimed_trigger_of_an_earlier_rho_was_delivered() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    triggers.save(once(), By::Person).await.unwrap();
    triggers.run("ci", None).await.unwrap();
    let state = std::fs::read(daemon.state_file()).unwrap();
    let mut state: serde_json::Value = serde_json::from_slice(&state).unwrap();
    state["triggers"][0]["claimed"] = "home".into();
    std::fs::write(daemon.state_file(), state.to_string()).unwrap();

    let triggers = daemon.start();
    assert!(!triggers.inbox(home()).has_runs());
    assert_eq!(triggers.list().triggers, []);
    triggers.save(once(), By::Person).await.unwrap();
}

// Covers: delivering the entire check despite the output limit and sending
// an existing result again after conversion to a repeating check
// Owner: service
#[tokio::test]
async fn setup_fits_the_first_result_and_replacement_establishes_a_new_baseline() {
    let daemon = Daemon::new();
    let triggers = daemon.start();
    let mut check = trigger(Some("cat lines"));
    check.when = Some(rho_protocol::TriggerTime::Once {
        at: None,
        every_seconds: Some(60),
    });
    std::fs::write(daemon.0.path().join("lines"), "z".repeat(2000)).unwrap();
    let output = triggers
        .save(check.clone(), By::Person)
        .await
        .unwrap()
        .unwrap();
    assert!(output.len() <= triggers.0.host.max_output_bytes());
    assert!(output.contains(rho_sdk::TRUNCATION_MARKER));
    check.when = Some(rho_protocol::TriggerTime::Every { seconds: 60 });
    assert!(triggers.save(check, By::Person).await.unwrap().is_some());
    assert_eq!(
        triggers.run("ci", None).await,
        Ok(TriggerRunAnswer::NothingNew)
    );
}

// Covers: an earlier v2 writer dropping a once schedule or a permission limit
// Owner: service
#[tokio::test]
async fn the_file_requires_only_the_features_still_in_use() {
    use serde_json::{json, Value};
    let daemon = Daemon::new();
    let state =
        || serde_json::from_slice::<Value>(&std::fs::read(daemon.state_file()).unwrap()).unwrap();
    let mut clock = trigger(None);
    clock.when = Some(rho_protocol::TriggerTime::Once {
        at: Some(super::unix_now_secs() + 3600),
        every_seconds: None,
    });
    let mut limited = Trigger::new(
        "limited",
        "Check.",
        TriggerTarget::Workspace {
            path: daemon.0.path().to_owned(),
        },
    );
    limited.permission_mode = Some(PermissionMode::Plan);
    daemon.start().save(clock, By::Person).await.unwrap();
    assert_eq!(state()["requires"], json!(["trigger_once"]));
    daemon.start().save(limited, By::Person).await.unwrap();
    assert_eq!(
        state()["requires"],
        json!(["trigger_limits", "trigger_once"])
    );
    daemon.start().remove("ci").unwrap();
    assert_eq!(state()["requires"], json!(["trigger_limits"]));
    daemon.start().remove("limited").unwrap();
    assert_eq!(state(), json!({"version":1,"triggers":[]}));
}
