//! The folder a lead gets when another session starts it: one of its own in
//! the rho home's `leads`, never its starting lead's.

use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionAnswer, SessionAttach, SessionNew},
    InputAnswer, InputRequestId, JobState, SessionAnswerParams, SessionAttachParams, SessionId,
    SessionNewParams, SessionSetup,
};
use serde_json::json;

use super::super::{answer, ask, native};
use super::{children, new_lead, Children};
use crate::{
    mcp::{call, elsewhere, stdio_server, stopped, Sandbox, DEADLINE},
    sessions::{settled_job, UNLOAD_SOON},
};

/// The folders in the sandbox's `leads`, by name; none while it is not made.
fn lead_folders(sandbox: &Sandbox) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(sandbox.isolated.rho_home().join("leads")) else {
        return Vec::new();
    };
    let mut folders: Vec<_> = entries
        .map(|entry| entry.unwrap().path().canonicalize().unwrap())
        .collect();
    folders.sort();
    folders
}

// Covers: a lead sees both projects before it acts and keeps them after
// unload. A bad project refuses the whole start.
// Owner: session-control new, through the daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_opens_with_its_projects() {
    let sandbox = Sandbox::new();
    let client = sandbox.start_daemon_with("inspect", &UNLOAD_SOON).await;
    let host = stdio_server(&sandbox, "inspect", &[], &[]).await;
    let workspace = elsewhere(&sandbox);
    let projects = ["api", "web"].map(|name| {
        let path = workspace.with_file_name(name);
        std::fs::create_dir(&path).unwrap();
        path
    });
    let start = |projects: serde_json::Value| json!({"workspace": workspace, "agent": "lead", "projects": projects, "prompt": "Fix the parser"});
    let file = sandbox.workspace.join("note.txt");
    std::fs::write(&file, "").unwrap();
    for bad in [
        PathBuf::from("relative"),
        sandbox.workspace.join("missing"),
        file,
    ] {
        let args = start(json!([projects[0], bad]));
        let error = call(&host, "new", args).await.unwrap_err();
        assert!(error.contains(&bad.display().to_string()), "{error}");
    }

    let started = call(&host, "new", start(json!(projects))).await.unwrap();
    let session = SessionId::new(started["session"].as_str().unwrap());
    let first = stopped(&host, &session).await;
    let request: serde_json::Value =
        serde_json::from_str(first["outcome"]["text"].as_str().unwrap()).unwrap();
    let system = request["messages"][0]["System"].as_str().unwrap();
    for project in &projects {
        let path = project.to_string_lossy().replace('\\', "/");
        assert!(
            system.contains(&path),
            "missing {path} in the first model request"
        );
    }
    sandbox.wait_unloaded(&session, /*times*/ 1).await;
    let reopened = client
        .request::<SessionAttach>(&SessionAttachParams {
            session,
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();
    assert_eq!(reopened.options.added_dirs, projects.to_vec());
}

// Covers: a lead that starts two leads with the same prompt and no
// `workspace` gives each a folder of its own, so neither reads or writes
// another's `BRIEF.md`; one that then fails to open leaves no folder.
// Owner: session-control new, through the daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_lead_a_lead_starts_works_in_a_folder_of_its_own() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let lead = new_lead(&sandbox, &client).await.session;
    let start = |id: &str, extra: serde_json::Value| {
        let mut arguments = json!({"action": "new", "agent": "lead", "prompt": "Fix the parser!"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut call = native(arguments);
        call["id"] = json!(id);
        call
    };

    let starts = json!([
        start("first", json!({"projects": [elsewhere(&sandbox)]})),
        start("second", json!({})),
        // Its open fails on a model no provider has.
        start(
            "unopened",
            json!({"prompt": "Unopened lead", "model": "no-such-provider/no-such-model"})
        ),
    ]);
    sandbox.prompt_tool_call(&client, &lead, &starts).await;
    let started = children(&sandbox, &client, &lead, Children::Started, 2).await;
    let mut workspaces: Vec<_> = started.into_iter().map(|job| job.workspace).collect();
    workspaces.sort();

    let leads = sandbox
        .isolated
        .rho_home()
        .canonicalize()
        .unwrap()
        .join("leads");
    let own = vec![leads.join("fix-the-parser"), leads.join("fix-the-parser-2")];
    assert_eq!(
        (workspaces, lead_folders(&sandbox)),
        (own.clone(), own),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a lead may not start a lead in its own folder, where the second
// would take or overwrite the first's `BRIEF.md`; a session that is no lead
// may start one in its folder, one outside the daemon included, and a lead
// one of another agent.
// Owner: session-control check, by the starter's agent as the daemon has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_no_lead_in_its_own_folder() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    // It takes no daemon turns, so no notice of a turn's end follows a result.
    let lead = client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: sandbox.client_environment(),
            agent: Some("lead".into()),
            setup: SessionSetup::default(),
            parent: None,
            grant: None,
            worktree: false,
        })
        .await
        .unwrap()
        .session;
    let plain = sandbox.new_session(&client).await;
    let here = |agent: &str| {
        json!({
            "action": "new",
            "workspace": sandbox.workspace,
            "agent": agent,
            "prompt": "hello",
        })
    };

    let refused = ask(&sandbox, &client, &host, &lead, here("lead")).await;
    let by_plain = ask(&sandbox, &client, &host, &plain, here("lead")).await;
    let of_another_agent = ask(&sandbox, &client, &host, &lead, here("default")).await;

    let mut run = tokio::process::Command::from(sandbox.rho("tool-call"));
    run.args(["run", "--no-save", &native(here("lead")).to_string()])
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true);
    let by_run = tokio::time::timeout(DEADLINE, run.output())
        .await
        .expect("the run ends")
        .unwrap();
    let by_run: serde_json::Value = serde_json::from_slice(&by_run.stdout)
        .unwrap_or_else(|_| panic!("a `new` result, not {by_run:?}"));

    assert_eq!(
        (
            by_run["workspace"].clone(),
            refused.is_err(),
            by_plain.map(|started| started["workspace"].clone()),
            of_another_agent.map(|started| started["workspace"].clone()),
        ),
        (
            json!(sandbox.workspace),
            true,
            Ok(json!(sandbox.workspace)),
            Ok(json!(sandbox.workspace)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the approval of a lead's start names the folder it would get, and
// denying it leaves nothing on disk.
// Owner: session-control check, which makes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_denied_lead_leaves_no_folder() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let host = stdio_server(&sandbox, "tool-call", &[], &[]).await;
    let agent = sandbox.new_session(&client).await;
    let start = native(json!({"action": "new", "agent": "lead", "prompt": "Ship it"}));

    sandbox.prompt_tool_call(&client, &agent, &start).await;
    let asked = stopped(&host, &agent).await;
    let request: InputRequestId = serde_json::from_value(asked["inputs"][0]["id"].clone()).unwrap();
    client
        .request::<SessionAnswer>(&SessionAnswerParams {
            session: agent.clone(),
            request,
            answer: InputAnswer::Deny { reason: None },
        })
        .await
        .unwrap();
    let job = settled_job(&sandbox, &client, &agent).await;

    let home = sandbox.isolated.rho_home().canonicalize().unwrap();
    assert_eq!(
        (
            asked["inputs"][0]["ask"]["operation"]["workspace"].clone(),
            job.state,
            home.join("leads").exists(),
        ),
        (
            json!(home.join("leads/ship-it")),
            JobState::Completed,
            false
        ),
        "answer: {}\nlog:\n{}",
        answer(&host, &agent).await,
        sandbox.isolated.daemon_log()
    );
}
