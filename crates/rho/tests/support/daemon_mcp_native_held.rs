//! A worker's question in a lead → orchestrator → worker tree: it goes to
//! the orchestrator, which started the worker, and up to the lead only
//! when the orchestrator's turn leaves it unanswered; the lead answers it,
//! or asks the person meanwhile, or lets it go to the person.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionAnswer},
    Client, InputAnswer, InputRequestId, JobListParams, JobState, JobSummary, Resolution,
    SessionAnswerParams, SessionEvent, SessionId,
};
use serde_json::json;

use super::{
    children, native, notified_times, report, script, session_in, taking_turns, told, tool_call,
    workspace_named, write_agent, Children,
};
use crate::{
    mcp::Sandbox,
    sessions::{settled_job, Follower},
};

/// The worker's question.
fn ask_color() -> serde_json::Value {
    tool_call(
        "ask",
        "questionnaire",
        json!({"questions": [{"id": "color", "question": "Which color?", "choices": ["Red", "Blue"]}]}),
    )
}

/// The `sessions` call that answers the question the notice names.
fn answer_notified() -> serde_json::Value {
    let mut call = native(json!({
        "action": "answer",
        "session": "$NOTIFIED_SESSION",
        "request": "$NOTIFIED_REQUEST",
        "answers": {"color": ["Blue"]},
    }));
    call["id"] = json!("answer");
    call
}

/// The sessions of a [`tree`].
struct Tree {
    lead: SessionId,
    orchestrator: SessionId,
    worker: SessionId,
}

/// A lead, the person's session, that starts an orchestrator in its own
/// workspace, which starts a worker that reports `done` and asks which
/// color. The lead runs `lead_steps` after starting it, the orchestrator
/// `orchestrator_steps` after starting the worker. Returns the sessions,
/// once the worker started.
async fn tree(
    sandbox: &Sandbox,
    client: &Client,
    lead_steps: Vec<Vec<serde_json::Value>>,
    orchestrator_steps: Vec<Vec<serde_json::Value>>,
) -> Tree {
    write_agent(sandbox, "reporter", "starter_hears: reports\n");
    let (orchestrator_work, worker_work) = (
        workspace_named(sandbox, "orchestrator-work"),
        workspace_named(sandbox, "worker-work"),
    );
    // Marks its report first, so its answer, the question's, is the report.
    let worker_steps = [vec![report("done"), ask_color()]];
    let mut start_worker = native(json!({
        "action": "new",
        "workspace": worker_work,
        "agent": "reporter",
        "prompt": script(&worker_steps),
    }));
    start_worker["id"] = json!("worker");
    let orchestrator_steps: Vec<_> = std::iter::once(vec![start_worker])
        .chain(orchestrator_steps)
        .collect();
    let mut start_orchestrator = native(json!({
        "action": "new",
        "workspace": orchestrator_work,
        "agent": "reporter",
        "prompt": script(&orchestrator_steps),
    }));
    start_orchestrator["id"] = json!("orchestrator");
    let lead_steps: Vec<_> = std::iter::once(vec![start_orchestrator])
        .chain(lead_steps)
        .collect();
    let lead = sandbox.new_session_with_setup(client, taking_turns()).await;
    sandbox
        .prompt_tool_call(client, &lead, &json!({ "script": lead_steps }))
        .await;
    let orchestrator = session_in(
        &children(sandbox, client, &lead, Children::Started, 1).await,
        None,
    );
    let worker = session_in(
        &children(sandbox, client, &orchestrator, Children::Started, 1).await,
        None,
    );
    Tree {
        lead,
        orchestrator,
        worker,
    }
}

/// What each session notification `notices` tells of a session says of its
/// state, cut to the state's name for a question, whose wording names the
/// request.
fn states(notices: &[String]) -> Vec<(String, String)> {
    told(notices)
        .into_iter()
        .map(
            |(session, state)| match state.split_once(", for an answer") {
                Some((waiting, _)) => (session, waiting.to_owned()),
                None => (session, state),
            },
        )
        .collect()
}

/// `session`'s job, as `rho/job/list` lists it.
async fn listed(client: &Client, session: &SessionId) -> JobSummary {
    let jobs = client
        .request::<JobList>(&JobListParams {})
        .await
        .unwrap()
        .jobs;
    jobs.into_iter()
        .filter(|job| job.session.as_ref() == Some(session))
        .max_by_key(|job| job.created_at)
        .expect("the session's job")
}

/// Who holds `session`'s open requests, as `rho/job/list` lists them.
async fn holders(client: &Client, session: &SessionId) -> Vec<Option<SessionId>> {
    listed(client, session)
        .await
        .live
        .map(|live| {
            live.inputs
                .iter()
                .map(|input| input.held_by.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Polls until `session`'s job waits for input, and returns who holds each
/// request it waits on.
async fn waiting(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    holders_now: impl Fn(&[Option<SessionId>]) -> bool,
) -> Vec<Option<SessionId>> {
    sandbox
        .poll_until("the session to wait on its request", async || {
            let job = listed(client, session).await;
            let held = holders(client, session).await;
            (job.state == JobState::WaitingForInput && holders_now(&held)).then_some(held)
        })
        .await
}

const SESSION_ANSWERED: &str = r#"{"answers":[{"id":"color","answer":"Blue"}],"source":"session"}"#;

// Covers: a worker's question that its orchestrator settles never wakes the
// lead. The orchestrator, which started the worker, holds the question and
// answers it on the turn its notice wakes; the worker reports with the
// answer, and the orchestrator then reports done, which is the lead's only
// wake.
// Owner: daemon question holders through the native `sessions` tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_its_orchestrator_settles_never_wakes_the_lead() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let Tree {
        lead,
        orchestrator,
        worker,
    } = tree(
        &sandbox,
        &client,
        vec![],
        vec![vec![answer_notified()], vec![report("done")]],
    )
    .await;

    let lead_notices = notified_times(&sandbox, &client, &lead, 1).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 2).await;
    let reported = |session: &SessionId| (session.to_string(), "completed, reporting done".into());

    assert_eq!(
        (
            states(&lead_notices),
            states(&orchestrator_notices),
            orchestrator_notices[1].contains(SESSION_ANSWERED),
        ),
        (
            vec![reported(&orchestrator)],
            vec![
                (worker.to_string(), "waiting_for_input".into()),
                reported(&worker),
            ],
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a worker's question that its orchestrator's turn leaves
// unanswered goes up to the lead, which the orchestrator reports to: the
// request is held by the orchestrator, then by the lead, as clients see it
// move; the lead's notice names the worker and the question, passed up by
// the orchestrator; the lead's answer, which only the starter could give
// before, reaches the worker, which reports with it. The lead wakes for the
// question and for the orchestrator's report, and for nothing else.
// Owner: daemon question holders (passing up) through the native tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_its_orchestrator_leaves_goes_up_to_the_lead_which_answers() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let Tree {
        lead,
        orchestrator,
        worker,
    } = tree(
        &sandbox,
        &client,
        vec![vec![answer_notified()], vec![]],
        vec![vec![], vec![report("done")]],
    )
    .await;
    let (mut follower, _) = Follower::attach(&sandbox, &worker, Vec::new(), None).await;
    follower
        .read_until(|event| matches!(event, SessionEvent::InputResolved { .. }))
        .await;

    let lead_notices = notified_times(&sandbox, &client, &lead, 2).await;
    let orchestrator_notices = notified_times(&sandbox, &client, &orchestrator, 2).await;
    // Who held the question, as the events an attached client replays and
    // follows show it move, and how it closed.
    let mut trail: Vec<String> = Vec::new();
    for (_, event) in &follower.events {
        let step = match event {
            SessionEvent::InputRequested { request } => format!("held by {:?}", request.held_by),
            SessionEvent::InputHolderChanged { held_by, .. } => format!("held by {held_by:?}"),
            SessionEvent::InputResolved { resolution, .. } => format!("{resolution:?}"),
            _ => continue,
        };
        if trail.last() != Some(&step) {
            trail.push(step);
        }
    }
    let reported = |session: &SessionId| (session.to_string(), "completed, reporting done".into());

    assert_eq!(
        (
            trail,
            states(&lead_notices),
            lead_notices[0].contains(&format!("passed up to you by session {orchestrator}")),
            orchestrator_notices[1].contains(SESSION_ANSWERED),
        ),
        (
            vec![
                format!("held by {:?}", Some(&orchestrator)),
                format!("held by {:?}", Some(&lead)),
                format!("{:?}", Resolution::AnsweredBySession),
            ],
            vec![
                (worker.to_string(), "waiting_for_input".into()),
                reported(&orchestrator),
            ],
            true,
            true,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: while the lead asks the person about a worker's question passed
// up to it, clients list the worker's request as held by the lead, both in
// `rho/job/list` (rho-ui) and in the worker's attach (the TUI), and only the
// lead's own question as the person's. Once the lead's turn ends without
// answering the worker, the question is the person's, whose answer the
// worker reports with.
// Owner: daemon question holders (the lead's hand-back) through the native
// tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_the_lead_asks_the_person_about_shows_as_the_leads() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let ask_person = tool_call(
        "ship",
        "questionnaire",
        json!({"questions": [{"id": "ship", "question": "Blue for the logo?", "choices": ["Yes", "No"]}]}),
    );
    let Tree {
        lead,
        orchestrator,
        worker,
    } = tree(
        &sandbox,
        &client,
        vec![vec![ask_person], vec![]],
        vec![vec![], vec![report("done")]],
    )
    .await;
    let lead_held = Some(lead.clone());
    let while_asking = waiting(&sandbox, &client, &worker, |held| {
        held == [lead_held.clone()]
    })
    .await;
    let lead_asks = waiting(&sandbox, &client, &lead, |held| held.len() == 1).await;
    let (_, attached) = Follower::attach(&sandbox, &worker, Vec::new(), None).await;
    let shown = attached
        .inputs
        .iter()
        .map(|input| (input.held_by.clone(), input.for_person()))
        .collect::<Vec<_>>();
    let answer = |id: &str, choice: &str| InputAnswer::Answers {
        answers: [(id.to_owned(), vec![choice.to_owned()])].into(),
    };
    client
        .request::<SessionAnswer>(&SessionAnswerParams {
            session: lead.clone(),
            request: InputRequestId(0),
            answer: answer("ship", "Yes"),
        })
        .await
        .unwrap();
    let after_lead = waiting(&sandbox, &client, &worker, |held| held == [None]).await;
    client
        .request::<SessionAnswer>(&SessionAnswerParams {
            session: worker.clone(),
            request: InputRequestId(0),
            answer: answer("color", "Red"),
        })
        .await
        .unwrap();
    let lead_notices = notified_times(&sandbox, &client, &lead, 2).await;
    settled_job(&sandbox, &client, &orchestrator).await;

    assert_eq!(
        (
            while_asking,
            lead_asks,
            shown,
            after_lead,
            states(&lead_notices)
        ),
        (
            vec![Some(lead.clone())],
            vec![None],
            vec![(Some(lead.clone()), false)],
            vec![None],
            vec![
                (worker.to_string(), "waiting_for_input".into()),
                (orchestrator.to_string(), "completed, reporting done".into()),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
