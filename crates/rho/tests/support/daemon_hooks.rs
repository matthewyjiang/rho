//! A daemon session's hooks: reading its hooks report never changes them,
//! and only `rho/session/hooks/reload` and a save that asks for it do.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        HooksConfigGet, HooksConfigSet, JobList, SessionAttach, SessionCancel, SessionHooksReload,
        SessionNew, SessionObserve, SessionReportRead,
    },
    Client, HookConfigChange, HookStatus, HooksConfigGetParams, HooksConfigScope,
    HooksConfigSetParams, HooksReach, HooksReloadOutcome, JobKind, JobListParams,
    SessionAttachParams, SessionCancelParams, SessionHooksReloadParams, SessionHooksReport,
    SessionId, SessionNewParams, SessionObserveParams, SessionReport, SessionReportData,
    SessionReportParams,
};
use serde_json::json;

use super::{
    detach::detach,
    sessions::{settled_job, Sandbox},
};

/// A user hooks file whose one observing hook, `notify`, appends `word` to
/// `log` once each run completes.
fn hooks_file(log: &Path, word: &str) -> String {
    let script = format!("cat > /dev/null; echo {word} >> '{}'", log.display());
    format!(
        "version = 1\n\n[[hook]]\nid = \"notify\"\non = \"run_completed\"\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\ntimeout = \"10s\"\n"
    )
}

/// Each listed hook as its id, status and the word its command appends.
fn listed(report: &SessionHooksReport) -> Vec<(String, HookStatus, String)> {
    report
        .hooks
        .iter()
        .map(|hook| {
            let script = hook.command.last().map(String::as_str).unwrap_or_default();
            let word = script
                .split_whitespace()
                .skip_while(|token| *token != "echo")
                .nth(1)
                .unwrap_or_default();
            (hook.id.clone(), hook.status, word.to_owned())
        })
        .collect()
}

async fn hooks_report(client: &Client, session: &SessionId) -> SessionHooksReport {
    let report = client
        .request::<SessionReportRead>(&SessionReportParams::new(
            session.clone(),
            SessionReport::Hooks,
        ))
        .await
        .expect("the hooks report reads")
        .report;
    match report {
        SessionReportData::Hooks(report) => report,
        report => panic!("not a hooks report: {report:?}"),
    }
}

/// Whether a reload of `session`'s hooks applied.
async fn reload(client: &Client, session: &SessionId) -> bool {
    let outcome = client
        .request::<SessionHooksReload>(&SessionHooksReloadParams::new(session.clone()))
        .await
        .expect("the reload is answered")
        .outcome;
    match outcome {
        HooksReloadOutcome::Reloaded => true,
        HooksReloadOutcome::Refused { .. } => false,
        outcome => panic!("an outcome this test does not know: {outcome:?}"),
    }
}

/// Prompts `session`, then waits until its `notify` hook has run `runs`
/// times in all, and returns the words it appended.
async fn prompt_and_wait(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    log: &Path,
    runs: usize,
) -> Vec<String> {
    sandbox.prompt(client, session).await.unwrap();
    settled_job(sandbox, client, session).await;
    sandbox
        .poll_until("the run_completed hook to run", async || {
            let words: Vec<String> = std::fs::read_to_string(log)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect();
            (words.len() >= runs).then_some(words)
        })
        .await
}

// Covers: reading a daemon session's hooks report after its hooks file was
// edited, or made invalid, reports the file as it is now (pending and stale
// hooks, the invalid file) and leaves the hooks the session runs as they
// were; reloading an invalid file keeps them too, and only a reload of a
// valid file changes them. Before the fix the read reloaded the session's
// hooks, and an invalid file failed it as an internal error.
// Owner: daemon session hooks report.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sessions_hooks_change_only_when_reloaded() {
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let file = home.join("hooks.toml");
    let log = home.join("notified.log");
    std::fs::write(&file, hooks_file(&log, "old")).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let session = sandbox.new_session(&client).await;
    prompt_and_wait(&sandbox, &client, &session, &log, 1).await;

    std::fs::write(&file, hooks_file(&log, "new")).unwrap();
    let edited = listed(&hooks_report(&client, &session).await);
    std::fs::write(&file, "version = 1\n\n[[hook]]\nid = \"notify\"\n").unwrap();
    let invalid = hooks_report(&client, &session).await;
    let invalid = (
        invalid.invalid.as_ref().map(|file| file.path.clone()),
        listed(&invalid),
    );
    let reloaded_invalid = reload(&client, &session).await;
    let ran_unchanged = prompt_and_wait(&sandbox, &client, &session, &log, 2).await;

    std::fs::write(&file, hooks_file(&log, "new")).unwrap();
    let reloaded_valid = reload(&client, &session).await;
    let after_reload = listed(&hooks_report(&client, &session).await);
    let ran_reloaded = prompt_and_wait(&sandbox, &client, &session, &log, 3).await;

    let hook = |status, word: &str| ("user:notify".to_owned(), status, word.to_owned());
    assert_eq!(
        (
            edited,
            invalid,
            reloaded_invalid,
            ran_unchanged,
            reloaded_valid,
            after_reload,
            ran_reloaded,
        ),
        (
            vec![
                hook(HookStatus::Pending, "new"),
                hook(HookStatus::Stale, "old"),
            ],
            (Some(file.clone()), vec![hook(HookStatus::Active, "old")]),
            false,
            vec!["old".to_owned(), "old".to_owned()],
            true,
            vec![hook(HookStatus::Active, "new")],
            vec!["old".to_owned(), "old".to_owned(), "new".to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a wrong entry that blocks tools leaves the other hooks running,
// and a session a person opens says it is missing until a reload finds it
// right, as does one that session starts. A detached run, with nobody there,
// does not open meanwhile, and names the entry.
// Owner: daemon session open.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_blocking_hook_is_told_to_a_person_and_stops_a_run_with_nobody_there() {
    const GUARD: &str = "\n[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\ntimeout = \"10s\"\n";
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let file = home.join("hooks.toml");
    let right = hooks_file(&home.join("notified.log"), "ran");
    std::fs::write(&file, format!("{right}{GUARD}")).unwrap();
    let client = sandbox.start_daemon("fixed").await;
    let missing = async |session: &SessionId| {
        let report = hooks_report(&client, session).await;
        let runs = listed(&report).len();
        let missing: Vec<_> = report
            .missing
            .into_iter()
            .map(|hook| (hook.path, hook.hook, hook.may_block))
            .collect();
        (missing, runs)
    };

    let persons = sandbox.new_session(&client).await;
    let started = client
        .request::<SessionNew>(
            &SessionNewParams::new(sandbox.workspace.clone(), sandbox.client_environment())
                .parent(Some(persons.clone())),
        )
        .await
        .expect("it opens as its starter did")
        .session;
    let wrong = [missing(&persons).await, missing(&started).await];
    let attach = SessionAttachParams::new(persons.clone(), sandbox.client_environment());
    let attached = client
        .request::<SessionAttach>(&attach)
        .await
        .expect("a person attaches");
    let refused = detach(&sandbox, "fixed", &["hello"]);

    std::fs::write(&file, &right).unwrap();
    let reloaded = reload(&client, &persons).await;
    let still = missing(&persons).await;
    let reloaded = reloaded && reload(&client, &started).await && reload(&client, &persons).await;
    let fixed = missing(&persons).await;
    let ran = detach(&sandbox, "fixed", &["hello"]);

    let guard = (vec![(file, Some("guard".to_owned()), true)], 1);
    assert_eq!(
        attached
            .missing
            .iter()
            .map(|hook| hook.hook.as_deref())
            .collect::<Vec<_>>(),
        [Some("guard")],
        "an attach says so too"
    );
    assert_eq!(still, guard, "the session it started still runs without it");
    let refusal = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        (wrong, refused.status.code(), refusal.contains("'guard'")),
        ([guard.clone(), guard], Some(2), true),
        "{refusal}"
    );
    assert_eq!(
        (reloaded, fixed, ran.status.code()),
        (true, (vec![], 1), Some(0)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a client that only observes hears of a wrong blocking hook too, of
// a session the daemon has loaded and of a subagent run under way. A list
// left out there reads as nothing being wrong.
// Owner: daemon session observe.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_observer_is_told_of_a_missing_blocking_hook() {
    const GUARD: &str =
        "version = 1\n\n[[hook]]\nid = \"guard\"\non = \"before_tool_use\"\ntimeout = \"10s\"\n";
    let sandbox = Sandbox::new();
    std::fs::write(sandbox.isolated.rho_home().join("hooks.toml"), GUARD).unwrap();
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    // The run's prompt is a call too: it asks and waits, so the run is under
    // way while it is observed.
    let ask = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {"questions": [{"id": "color", "question": "Which color?", "choices": ["Red"]}]},
    });
    let delegate = json!({
        "id": "delegate",
        "name": "agent",
        "arguments": {"agent_id": "worker", "prompt": ask.to_string()},
    });
    sandbox.prompt_tool_call(&client, &session, &delegate).await;
    let run = sandbox
        .poll_until("the run's stream to open", async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            let run = (jobs.jobs.into_iter())
                .find(|job| job.kind == JobKind::Subagent && job.live.is_some())?;
            run.session
        })
        .await;

    let mut missing = Vec::new();
    for session in [session, run] {
        let params = SessionObserveParams::new(session);
        let observed = client.request::<SessionObserve>(&params).await.unwrap();
        let hooks = observed.missing.into_iter();
        missing.push(hooks.map(|hook| hook.hook).collect::<Vec<_>>());
    }
    let guard = vec![Some("guard".to_owned())];
    assert_eq!(
        missing,
        [guard.clone(), guard],
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a hook saved with reach `open_sessions` while a session's turn runs
// reaching it only at the next reload, or during that turn; the session that
// can't take it left unnamed; and a plain write reaching open sessions.
// Owner: daemon hooks config protocol.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_hook_reaches_open_sessions_once_their_turn_has_ended() {
    let sandbox = Sandbox::new();
    let home = sandbox.isolated.rho_home();
    let log = home.join("notified.log");
    std::fs::write(home.join("hooks.toml"), hooks_file(&log, "old")).unwrap();
    // The fixture makes the call the prompt spells out as JSON.
    let client = sandbox.start_daemon("tool-call").await;
    let session = sandbox.new_session(&client).await;
    let save = async |word: &str, on: &str, reach: HooksReach| {
        let read = client
            .request::<HooksConfigGet>(&HooksConfigGetParams::new(HooksConfigScope::User))
            .await
            .unwrap();
        let script = format!("cat > /dev/null; echo {word} >> '{}'", log.display());
        let value = json!({"on": on, "command": ["/bin/sh", "-c", script], "timeout": "10s"});
        let id = if on == "run_completed" {
            "notify"
        } else {
            "guard"
        };
        let changes = vec![HookConfigChange::Put {
            id: id.to_owned(),
            value,
        }];
        let params = HooksConfigSetParams::new(HooksConfigScope::User, read.revision, changes);
        let saved = client
            .request::<HooksConfigSet>(&params.reaching(reach))
            .await
            .unwrap();
        saved.open_sessions.map(|open| open.needs_reopen)
    };
    let words = async || {
        let report = hooks_report(&client, &session).await;
        let active = listed(&report).into_iter();
        active
            .filter(|(_, status, _)| matches!(status, HookStatus::Active | HookStatus::Stale))
            .map(|(_, _, word)| word)
            .collect::<Vec<_>>()
    };

    let plain = save("plain", "run_completed", HooksReach::NewSessions).await;
    let after_plain = words().await;

    // It asks and waits, so its turn is under way through the saves.
    let ask = json!({
        "id": "ask",
        "name": "questionnaire",
        "arguments": {"questions": [{"id": "color", "question": "Which color?", "choices": ["Red"]}]},
    });
    sandbox.prompt_tool_call(&client, &session, &ask).await;
    let taken = save("new", "run_completed", HooksReach::OpenSessions).await;
    let blocking = save("guard", "before_tool_use", HooksReach::OpenSessions).await;
    client
        .request::<SessionCancel>(&SessionCancelParams::new(session.clone()))
        .await
        .unwrap();
    settled_job(&sandbox, &client, &session).await;
    let after = sandbox
        .poll_until("the turn's end to bring the saved hook", async || {
            let words = words().await;
            (words != ["old"]).then_some(words)
        })
        .await;

    assert_eq!(
        (plain, after_plain, taken, blocking, after),
        (
            None,
            vec!["old".to_owned()],
            Some(vec![]),
            Some(vec![session]),
            vec!["new".to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
