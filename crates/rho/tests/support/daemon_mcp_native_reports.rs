//! Sessions another session starts as an agent that reports to its starter
//! (`starter_hears: reports`), driven through the native `sessions` tool
//! like the rest of [`super`]: such a session runs on the daemon's turns,
//! with no client attached.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionNew},
    Client, JobListParams, JobState, JobSummary, SessionId, SessionNewParams, SessionNewResponse,
};
use serde_json::json;

use super::{
    attach_taking_turns, job_of, native, notified, restart, session_notifications,
    started_while_idle, taking_turns,
};
use crate::{
    mcp::{bash, Sandbox, BLOCKED},
    sessions::settled_job,
};

#[path = "daemon_mcp_native_done.rs"]
mod done;
#[path = "daemon_mcp_native_held.rs"]
mod held;
#[path = "daemon_mcp_native_lead.rs"]
mod lead;
#[path = "daemon_mcp_native_lead_folder.rs"]
mod lead_folder;
#[path = "daemon_mcp_native_peers.rs"]
mod peers;
#[path = "daemon_mcp_native_piled.rs"]
mod piled;
#[path = "daemon_mcp_native_stopped.rs"]
mod stopped;

/// A user agent file named `id`, with `front_matter` added to its own.
fn write_agent(sandbox: &Sandbox, id: &str, front_matter: &str) {
    let agents = sandbox.isolated.home.join(".agents/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join(format!("{id}.md")),
        format!("---\ndescription: {id}\n{front_matter}---\nWork on your own.\n"),
    )
    .unwrap();
}

/// A directory of its own under `sandbox`'s home, by `name`.
fn workspace_named(sandbox: &Sandbox, name: &str) -> std::path::PathBuf {
    let dir = sandbox.isolated.home.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// Which of a session's children [`children`] counts.
#[derive(Clone, Copy)]
enum Children {
    /// Each one started, whether its turn still runs or ended.
    Started,
    /// Only those whose turn still runs.
    Running,
}

/// The jobs of `parent`'s children that `which` counts, once there are
/// `count` and `parent`'s own turn ended.
async fn children(
    sandbox: &Sandbox,
    client: &Client,
    parent: &SessionId,
    which: Children,
    count: usize,
) -> Vec<JobSummary> {
    let parent_job = job_of(client, parent).await.id;
    // What the last poll saw, which a timeout reports.
    let last = std::sync::Mutex::new(Vec::new());
    let seen = || {
        let jobs = last.lock().unwrap();
        let states = jobs
            .iter()
            .map(|job: &JobSummary| (&job.session, &job.parent, job.state));
        format!(" (last seen: {:?})", states.collect::<Vec<_>>())
    };
    let wanted = "children once their parent's turn ended";
    sandbox
        .poll_until_seeing(wanted, seen, async || {
            let jobs = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap()
                .jobs;
            *last.lock().unwrap() = jobs.clone();
            let parent_ended = jobs
                .iter()
                .any(|job| job.id == parent_job && job.state == JobState::Completed);
            let counted: Vec<JobSummary> = jobs
                .into_iter()
                .filter(|job| job.parent.as_ref() == Some(&parent_job))
                .filter(|job| match which {
                    Children::Started => true,
                    Children::Running => job.state == JobState::Running,
                })
                .collect();
            (parent_ended && counted.len() == count).then_some(counted)
        })
        .await
}

/// A new `lead` session that takes the daemon's turns, as a person's
/// client opens one.
pub(super) async fn new_lead(sandbox: &Sandbox, client: &Client) -> SessionNewResponse {
    client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: sandbox.client_environment(),
            agent: Some("lead".into()),
            setup: taking_turns(),
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .unwrap()
}

/// The session of the one job in `jobs`, which runs in `workspace` if
/// one is named.
fn session_in(jobs: &[JobSummary], workspace: Option<&std::path::Path>) -> SessionId {
    let mut found = jobs
        .iter()
        .filter(|job| workspace.is_none_or(|workspace| job.workspace == workspace));
    match (found.next(), found.next()) {
        (Some(job), None) => job.session.clone().expect("a session's job"),
        _ => panic!("one job in {workspace:?}, not {jobs:?}"),
    }
}

/// `session`'s session notifications, once it took `count` and settled.
async fn notified_times(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    count: usize,
) -> Vec<String> {
    sandbox
        .poll_until("the session to take its notifications", async || {
            (session_notifications(sandbox, session).len() >= count).then_some(())
        })
        .await;
    settled_job(sandbox, client, session).await;
    session_notifications(sandbox, session)
}

// Covers: a session another session starts as an agent with
// `starter_hears: reports` runs on the daemon's turns. No client follows it,
// yet the end of the turn of a session it started wakes it, and still does
// once `rho daemon restart` unloaded it and its starter's prompt reopened
// it, though a prompt carries no setup. A session started alongside it as
// an agent without the field takes no notification, as before; its worker
// ends first, so a wake would have come before the reporting one's.
// Owner: daemon session open (the turns of a started session).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_that_reports_hears_its_own_sessions_across_a_restart() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    write_agent(&sandbox, "plain", "");
    let (reporter_work, plain_work) = (
        workspace_named(&sandbox, "reporter-work"),
        workspace_named(&sandbox, "plain-work"),
    );
    let client = sandbox.start_daemon("tool-call").await;
    // A person's session, prompted and never attached.
    let lead = sandbox.new_session(&client).await;
    let worker = |workspace: &std::path::Path, go: &str| {
        native(json!({
            "action": "new",
            "workspace": workspace,
            "prompt": bash(&format!("while [ ! -e {go} ]; do sleep 0.02; done")),
        }))
        .to_string()
    };
    // Both in one model reply, so each call takes its own id.
    let start = |agent: &str, workspace: &std::path::Path| {
        let mut call = native(json!({
            "action": "new",
            "workspace": workspace,
            "agent": agent,
            "prompt": worker(workspace, "go"),
        }));
        call["id"] = json!(agent);
        call
    };
    sandbox
        .prompt_tool_call(
            &client,
            &lead,
            &json!([
                start("plain", &plain_work),
                start("reporter", &reporter_work)
            ]),
        )
        .await;
    let started = children(&sandbox, &client, &lead, Children::Started, 2).await;
    let (plain, reporter) = (
        session_in(&started, Some(&plain_work)),
        session_in(&started, Some(&reporter_work)),
    );
    let plain_worker = session_in(
        &children(&sandbox, &client, &plain, Children::Running, 1).await,
        None,
    );
    let first_worker = session_in(
        &children(&sandbox, &client, &reporter, Children::Running, 1).await,
        None,
    );

    std::fs::write(plain_work.join("go"), "").unwrap();
    settled_job(&sandbox, &client, &plain_worker).await;
    std::fs::write(reporter_work.join("go"), "").unwrap();
    notified_times(&sandbox, &client, &reporter, 1).await;
    let plain_notices = session_notifications(&sandbox, &plain);
    let client = restart(&sandbox).await;
    let again = native(json!({
        "action": "prompt",
        "session": reporter,
        "prompt": worker(&reporter_work, "go-again"),
    }));
    sandbox.prompt_tool_call(&client, &lead, &again).await;
    let second_worker = session_in(
        &children(&sandbox, &client, &reporter, Children::Running, 1).await,
        None,
    );
    std::fs::write(reporter_work.join("go-again"), "").unwrap();
    let notices = notified_times(&sandbox, &client, &reporter, 2).await;
    let names = |text: &String| {
        (
            text.contains(first_worker.as_str()),
            text.contains(second_worker.as_str()),
        )
    };

    assert_eq!(
        (plain_notices, notices.iter().map(names).collect::<Vec<_>>()),
        (Vec::<String>::new(), vec![(true, false), (false, true)]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: `rho daemon restart` interrupts the turn of a session that reports
// to its starter. No client follows that session to continue the turn, so
// once a client that takes the daemon's turns attaches to the starter, the
// starter is told the turn was interrupted, as of any started session's,
// rather than wait on it for good.
// Owner: daemon wake for started sessions, across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_tells_the_starter_its_reporting_sessions_turn_was_interrupted() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    let workspace = workspace_named(&sandbox, "reporter-work");
    let client = sandbox.start_daemon("tool-call").await;
    let agent = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let start = native(json!({
        "action": "new",
        "workspace": workspace,
        "agent": "reporter",
        "prompt": bash(BLOCKED),
    }));
    sandbox.prompt_tool_call(&client, &agent, &start).await;
    let reporter = started_while_idle(&sandbox, &client, &agent).await;

    let client = restart(&sandbox).await;
    attach_taking_turns(&sandbox, &client, &agent).await;
    let notices = notified(&sandbox, &client, &agent).await;
    let reporter_state = job_of(&client, &reporter).await.state;

    assert_eq!(
        (
            reporter_state,
            notices
                .iter()
                .map(|text| text.contains(reporter.as_str()))
                .collect::<Vec<_>>(),
        ),
        (JobState::Interrupted, vec![true]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// A tool call to `name` with `arguments`, under id `id`, so that calls in
/// one model reply stay apart.
fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> serde_json::Value {
    json!({"id": id, "name": name, "arguments": arguments})
}

/// A `tool-call` fixture script, as a session's first prompt: the session
/// answers its nth input, prompt or notice, with step n's calls.
fn script(steps: &[Vec<serde_json::Value>]) -> String {
    json!({ "script": steps }).to_string()
}

/// The call that reports `kind` to the session's starter.
fn report(kind: &str) -> serde_json::Value {
    tool_call("report", "report_to_starter", json!({ "kind": kind }))
}

/// Each session a session notification in `notices` tells of, with what it
/// says of that session's state, from the notification's summary lines.
pub(super) fn told(notices: &[String]) -> Vec<(String, String)> {
    notices
        .iter()
        .flat_map(|text| text.lines())
        .filter_map(|line| {
            let (session, state) = line.strip_prefix("session ")?.split_once(": ")?;
            // Past the session's id, its name.
            let session = session.split_once(' ').map_or(session, |(id, _)| id);
            Some((session.to_owned(), state.to_owned()))
        })
        .collect()
}

/// Works until `go` appears in its workspace, then reports.
fn worker(id: &str, workspace: &std::path::Path) -> serde_json::Value {
    let wait = format!(
        "while [ ! -e {} ]; do sleep 0.02; done",
        workspace.join("go").display()
    );
    let steps = [
        vec![tool_call(
            "process",
            "process",
            json!({"action": "start", "command": wait}),
        )],
        vec![report("done")],
    ];
    let mut call = native(json!({
        "action": "new",
        "workspace": workspace,
        "agent": "pr-worker",
        "prompt": script(&steps),
    }));
    call["id"] = json!(id);
    call
}

// Covers: the lead's flow for a workstream, on the built-in agents. A new
// `lead` starts an `orchestrator`, which starts two `pr-worker`s. Each
// worker's first turn ends without a report while its work runs, and tells
// no one; each worker's report wakes the orchestrator once. The
// orchestrator's turn after the first report ends without one too, and its
// report after the second wakes the lead: exactly one wake for the whole
// workstream.
// Owner: daemon wake for started sessions (what a reporting session tells).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_two_worker_workstream_wakes_the_lead_once() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let (orchestrator_work, first_work, second_work) = (
        workspace_named(&sandbox, "orchestrator-work"),
        workspace_named(&sandbox, "first-work"),
        workspace_named(&sandbox, "second-work"),
    );
    let client = sandbox.start_daemon("tool-call").await;
    let lead = new_lead(&sandbox, &client).await.session;
    let orchestrator_steps = [
        vec![worker("first", &first_work), worker("second", &second_work)],
        vec![],
        vec![report("done")],
    ];
    let start = native(json!({
        "action": "new",
        "workspace": orchestrator_work,
        "agent": "orchestrator",
        "prompt": script(&orchestrator_steps),
    }));
    sandbox.prompt_tool_call(&client, &lead, &start).await;
    let orchestrator = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );
    let workers = children(&sandbox, &client, &orchestrator, Children::Started, 2).await;
    let (first, second) = (
        session_in(&workers, Some(&first_work)),
        session_in(&workers, Some(&second_work)),
    );

    std::fs::write(first_work.join("go"), "").unwrap();
    notified_times(&sandbox, &client, &orchestrator, 1).await;
    std::fs::write(second_work.join("go"), "").unwrap();
    let lead_notices = notified_times(&sandbox, &client, &lead, 1).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 2).await;
    let reported =
        |session: &SessionId| (session.to_string(), "completed, reporting done".to_owned());

    assert_eq!(
        (told(&lead_notices), told(&orchestrator_notices)),
        (
            vec![reported(&orchestrator)],
            vec![reported(&first), reported(&second)],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session that reports to its starter and stops, its turn ended
// without a report and nothing left to wake it, will never report on its
// own; its starter is told it stopped without a report, with its last
// answer, rather than wait on it for good.
// Owner: daemon wake for started sessions (the safety net).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reporting_session_that_stops_without_a_report_tells_its_starter_so() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    write_agent(&sandbox, "reporter", "starter_hears: reports\n");
    let workspace = workspace_named(&sandbox, "reporter-work");
    let client = sandbox.start_daemon("tool-call").await;
    let lead = sandbox
        .new_session_with_setup(&client, taking_turns())
        .await;
    let steps = [vec![tool_call(
        "bash",
        "bash",
        json!({"command": "echo stopped here"}),
    )]];
    let start = native(json!({
        "action": "new",
        "workspace": workspace,
        "agent": "reporter",
        "prompt": script(&steps),
    }));
    sandbox.prompt_tool_call(&client, &lead, &start).await;
    let reporter = session_in(
        &children(&sandbox, &client, &lead, Children::Started, 1).await,
        None,
    );

    let notices = notified_times(&sandbox, &client, &lead, 1).await;

    assert_eq!(
        (
            told(&notices),
            notices.iter().any(|text| text.contains("stopped here")),
        ),
        (
            vec![(
                reporter.to_string(),
                "completed, but stopped without reporting: nothing is left to wake it, and \
                 its last turn ended without a report"
                    .to_owned()
            )],
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
