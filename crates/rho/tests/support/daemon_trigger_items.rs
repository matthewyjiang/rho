//! A trigger that keeps a session for each item of its lines, through the real
//! binary: that they run side by side, and where an item's later lines go.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobList, SessionNew, TriggersRun, TriggersSave},
    Client, JobListParams, JobState, JobSummary, SessionId, SessionNewParams, SessionSetup,
    Trigger, TriggerRunAnswer, TriggerTarget, TriggersRunParams, TriggersSaveParams,
};
use serde_json::json;

use super::sessions::{settled_job, Sandbox};

async fn run(client: &Client, text: &str) -> Option<SessionId> {
    let params = TriggersRunParams::new("q", Some(text.to_owned()));
    match client.request::<TriggersRun>(&params).await.unwrap() {
        TriggerRunAnswer::Started { session } => Some(session),
        TriggerRunAnswer::Waiting { session } => session,
        other => panic!("{other:?}"),
    }
}

/// The jobs of the trigger's sessions, by title.
async fn jobs(client: &Client) -> Vec<(String, JobSummary)> {
    let list = client.request::<JobList>(&JobListParams {}).await.unwrap();
    let titled = list.jobs.into_iter().filter_map(|job| {
        let title = job.child.as_ref()?.title.clone()?;
        title.starts_with("q ").then_some((title, job))
    });
    titled.collect()
}

// Covers: a trigger's items that start one after another ended instead of each
// at once; and an item's later line that opens a second session
// Owner: daemon triggers (the sessions of items)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_item_gets_one_session_beside_the_others() {
    let sandbox = Sandbox::new();
    sandbox.set_config("bypass", "agent_concurrency = 1\n");
    let client = sandbox.start_daemon("tool-call").await;
    let parent = sandbox.new_session(&client).await;
    let child = client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: sandbox.client_environment(),
            agent: None,
            setup: SessionSetup::default(),
            parent: Some(parent.clone()),
            grant: None,
            worktree: false,
        })
        .await
        .unwrap()
        .session;
    // The one slot there is.
    let blocked = json!({"id": "bash", "name": "bash", "arguments": {
        "command": "while [ ! -e go ]; do sleep 0.02; done",
    }});
    sandbox.prompt_tool_call(&client, &child, &blocked).await;

    let target = TriggerTarget::Workspace {
        path: sandbox.workspace.clone(),
    };
    let mut trigger = Trigger::new("q", "Look.", target);
    trigger.per_item = true;
    // An agent's, as only a job with a parent has a title.
    let params = TriggersSaveParams::new(trigger).asked_by(Some(parent));
    client.request::<TriggersSave>(&params).await.unwrap();
    run(&client, "urgent one\nlast one\nbefore one\nurgent two\n").await;
    let mut before = sandbox
        .poll_until("each item's turn to be in line", async || {
            let mut jobs = jobs(&client).await;
            jobs.retain(|(_, job)| job.queue.is_some());
            (jobs.len() == 3).then_some(jobs)
        })
        .await;
    before.sort_by(|(one, _), (other, _)| one.cmp(other));
    let titles: Vec<_> = before.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(titles, ["q · before", "q · last", "q · urgent"]);

    std::fs::write(sandbox.workspace.join("go"), "").unwrap();
    for (_, job) in &before {
        settled_job(&sandbox, &client, job.session.as_ref().unwrap()).await;
    }
    let took = run(&client, "last two\n").await.unwrap();
    let ended = settled_job(&sandbox, &client, &took).await;
    before.retain(|(title, _)| title == "q · last");
    assert_eq!(before[0].1.session, Some(took));
    assert_eq!(ended.state, JobState::Completed);
    assert_eq!(jobs(&client).await.len(), 3);
}
