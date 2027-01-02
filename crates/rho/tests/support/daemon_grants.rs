//! The grant and parent the daemon holds on each session's job (#1780),
//! through the real binary: what a session's turn may do through session
//! control is what the daemon recorded, not what its caller's environment
//! says. A session another session started is held to the grant it opened
//! with, which is no more than its parent's turn could give (#1796). A
//! session's turns run at the depth it opened at, whatever depth a prompt
//! or a reopen names; those only narrow its scope.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{
        JobList, SessionAttach, SessionDelete, SessionNew, SessionNewQueried, SessionPrompt,
    },
    Client, ClientEnvironment, ContentBlock, DeleteWork, ErrorCode, GrantAccess, GrantWorkspaces,
    JobListParams, JobSummary, PermissionMode, SessionAttachParams, SessionDeleteParams,
    SessionGrant, SessionId, SessionNewParams, SessionNewQuery, SessionPromptParams, SessionSetup,
};
use serde_json::{json, Value};

use super::sessions::{settled_job, Sandbox, UNLOAD_SOON};

/// The job of `session`'s turns.
async fn job_of(client: &Client, session: &SessionId) -> JobSummary {
    client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .into_iter()
        .find(|job| job.session.as_ref() == Some(session))
        .expect("the daemon lists the session's job")
}

/// Opens a session in the sandbox's workspace for a client with
/// `environment`, naming `parent` and `grant`.
async fn open(
    sandbox: &Sandbox,
    client: &Client,
    environment: ClientEnvironment,
    parent: Option<&SessionId>,
    grant: Option<SessionGrant>,
) -> SessionId {
    client
        .request::<SessionNew>(&SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment,
            agent: None,
            setup: SessionSetup::default(),
            parent: parent.cloned(),
            grant,
            worktree: false,
        })
        .await
        .unwrap()
        .session
}

/// Runs one turn of `session` under `grant` whose shell records the
/// session-control variables its processes see, and returns them: the depth,
/// and the scope as the JSON it carries, `null` when unset.
async fn seen_in_a_turn(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    grant: Option<SessionGrant>,
) -> (String, Value) {
    let record =
        "printf '%s\\n%s' \"${RHO_SESSION_DEPTH-unset}\" \"${RHO_SESSION_SCOPE-null}\" > grant.txt";
    let call = json!({"id": "bash", "name": "bash", "arguments": {"command": record}});
    client
        .request::<SessionPrompt>(&SessionPromptParams {
            author: rho_protocol::PromptAuthor::Person,
            session: session.clone(),
            content: vec![ContentBlock::Text {
                text: call.to_string(),
            }],
            timeout_ms: None,
            environment: sandbox.client_environment(),
            idempotency_key: None,
            grant,
        })
        .await
        .unwrap();
    settled_job(sandbox, client, session).await;
    let seen = std::fs::read_to_string(sandbox.workspace.join("grant.txt")).unwrap();
    let (depth, scope) = seen.split_once('\n').expect("a depth and a scope");
    (depth.to_owned(), serde_json::from_str(scope).unwrap())
}

/// A grant that reaches only the sandbox's workspace, at `depth`.
fn limited_to_the_workspace(sandbox: &Sandbox, depth: u32) -> SessionGrant {
    SessionGrant {
        depth,
        access: GrantAccess::Write,
        workspaces: GrantWorkspaces::Only(vec![sandbox.workspace.clone()]),
        origin: None,
        max_permission_mode: None,
    }
}

// Covers: the daemon records the grant a request names on the session's job
// and writes the session's variables from it, over what the client's
// environment carried; a session started naming a parent records the
// parent's job beside the grant it named; a prompt's grant scopes the
// turn of a session that opened without a limit, which stays at depth 0
// whatever depth the prompt names, and a prompt that names none from an
// environment that carries none leaves no limit (#1780).
// Owner: daemon job records, session grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_daemon_holds_each_sessions_grant_and_parent_on_its_job() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let opening = SessionGrant {
        depth: 0,
        access: GrantAccess::Write,
        workspaces: GrantWorkspaces::Any,
        origin: None,
        max_permission_mode: None,
    };
    let prompting = SessionGrant {
        depth: 2,
        access: GrantAccess::Read,
        workspaces: GrantWorkspaces::Any,
        origin: None,
        max_permission_mode: None,
    };
    let deeper = limited_to_the_workspace(&sandbox, 2);
    // What the caller's environment claims loses to the grant it names.
    let claiming_deeper = sandbox
        .client_environment()
        .into_iter()
        .chain([("RHO_SESSION_DEPTH".to_owned(), "7".to_owned())])
        .collect();

    let parent = open(&sandbox, &client, claiming_deeper, None, Some(opening)).await;
    let opened = job_of(&client, &parent).await;
    let child = open(
        &sandbox,
        &client,
        sandbox.client_environment(),
        Some(&parent),
        Some(deeper.clone()),
    )
    .await;
    let started = job_of(&client, &child).await;
    let under_a_grant = seen_in_a_turn(&sandbox, &client, &parent, Some(prompting.clone())).await;
    let prompted = job_of(&client, &parent).await.grant;
    let by_a_person = seen_in_a_turn(&sandbox, &client, &parent, None).await;
    let afterwards = job_of(&client, &parent).await.grant;

    assert_eq!(
        (
            (opened.parent.clone(), opened.grant),
            (started.parent, started.grant),
            (under_a_grant, prompted),
            (by_a_person, afterwards),
        ),
        (
            (None, None),
            (Some(opened.id), Some(deeper)),
            (
                (
                    "0".to_owned(),
                    json!({"access": "read", "workspaces": "any"})
                ),
                Some(SessionGrant {
                    depth: 0,
                    ..prompting
                })
            ),
            (("unset".to_owned(), Value::Null), None),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session that opened without a limit, which the daemon unloaded
// and an attach reopens, runs under the grant the attaching client's
// environment carries, at its own depth, and its job says so: the record
// never keeps a last turn's grant the reopened session's processes no
// longer see (#1780).
// Owner: daemon job records, session grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_sessions_job_holds_the_grant_it_reopened_under() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let limited = limited_to_the_workspace(&sandbox, 1);
    let session = open(&sandbox, &client, sandbox.client_environment(), None, None).await;
    seen_in_a_turn(&sandbox, &client, &session, Some(limited.clone())).await;
    let before = job_of(&client, &session).await.grant;
    sandbox.wait_unloaded(&session, /*times*/ 1).await;

    // Kept attached, so the session stays loaded while its job is read.
    let (person, _notifications) = sandbox.connect_following().await;
    person
        .request::<SessionAttach>(&SessionAttachParams {
            session: session.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();
    let reopened = job_of(&client, &session).await.grant;

    assert_eq!(
        (before, reopened),
        (
            Some(SessionGrant {
                depth: 0,
                ..limited
            }),
            None
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session another session started never runs with more than its
// parent's turn could give: opened asking for no limit, it gets the
// parent's scope one level below the parent's own depth, and its job
// reports that as its limit; a person's prompt into it, which asks for no
// limit, runs under the same limit, in the record and in what its
// processes see; a prompt that asks for less scope gets less, at the
// session's own depth whatever depth it names; and the parent, a session a
// person opened without a limit, has none and loses its turn's grant to a
// person's prompt as before (#1796).
// Owner: daemon job records, session grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_another_started_is_held_to_its_parents_grant() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let everything = SessionGrant {
        depth: 0,
        access: GrantAccess::Write,
        workspaces: GrantWorkspaces::Any,
        origin: None,
        max_permission_mode: None,
    };
    let held = limited_to_the_workspace(&sandbox, 1);
    let less = SessionGrant {
        depth: 5,
        access: GrantAccess::Read,
        workspaces: GrantWorkspaces::Any,
        origin: None,
        max_permission_mode: None,
    };
    let held_and_less = SessionGrant {
        access: GrantAccess::Read,
        ..held.clone()
    };
    let scope_seen =
        |access: &str| json!({"access": access, "workspaces": {"only": [sandbox.workspace]}});

    let parent = open(&sandbox, &client, sandbox.client_environment(), None, None).await;
    // The grant the parent's turn runs under when the child starts.
    seen_in_a_turn(
        &sandbox,
        &client,
        &parent,
        Some(limited_to_the_workspace(&sandbox, 1)),
    )
    .await;
    let child = open(
        &sandbox,
        &client,
        sandbox.client_environment(),
        Some(&parent),
        Some(everything),
    )
    .await;
    let limits = |job: JobSummary| (job.grant, job.grant_limit);
    let opened = limits(job_of(&client, &child).await);
    let by_a_person = seen_in_a_turn(&sandbox, &client, &child, None).await;
    let prompted = limits(job_of(&client, &child).await);
    let asking_less = seen_in_a_turn(&sandbox, &client, &child, Some(less)).await;
    let narrowed = limits(job_of(&client, &child).await);
    let parent_by_a_person = seen_in_a_turn(&sandbox, &client, &parent, None).await;
    let parents = limits(job_of(&client, &parent).await);

    assert_eq!(
        (
            opened,
            (by_a_person, prompted),
            (asking_less, narrowed),
            (parent_by_a_person, parents),
        ),
        (
            (Some(held.clone()), Some(held.clone())),
            (
                ("1".to_owned(), scope_seen("write")),
                (Some(held.clone()), Some(held.clone()))
            ),
            (
                ("1".to_owned(), scope_seen("read")),
                (Some(held_and_less), Some(held.clone()))
            ),
            (("unset".to_owned(), Value::Null), (None, None)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session another session started, unloaded and reopened by a
// person's attach, whose environment carries no limit, reopens under its
// limit: its job says so, and so does what the processes the reopen starts
// see, before any prompt (#1796).
// Owner: daemon job records, session grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_child_session_keeps_its_limit() {
    let sandbox = Sandbox::new();
    // Records the depth each session's processes see when it opens, then
    // exits; the session goes on without the server's tools.
    let opened = sandbox.isolated.home.join("opened.txt");
    sandbox.set_config(
        "bypass",
        &format!(
            "[mcp.servers.probe]\ntransport = \"stdio\"\ncommand = \"/bin/sh\"\nargs = [\"-c\", {:?}]\n",
            format!("echo \"${{RHO_SESSION_DEPTH-unset}}\" >> {}", opened.display())
        ),
    );
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let held = limited_to_the_workspace(&sandbox, 1);
    let parent = open(&sandbox, &client, sandbox.client_environment(), None, None).await;
    let child = open(
        &sandbox,
        &client,
        sandbox.client_environment(),
        Some(&parent),
        Some(held.clone()),
    )
    .await;
    // A turn saves the session, so the unload keeps it to reopen.
    seen_in_a_turn(&sandbox, &client, &child, Some(held.clone())).await;
    sandbox.wait_unloaded(&child, /*times*/ 1).await;

    // Kept attached, so the session stays loaded while its job is read.
    let (person, notifications) = sandbox.connect_following().await;
    person
        .request::<SessionAttach>(&SessionAttachParams {
            session: child.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();
    let reopened = job_of(&client, &child).await.grant;
    drop((person, notifications));
    // An unload ends after the servers the reopen started.
    sandbox.wait_unloaded(&child, /*times*/ 2).await;
    let mut depths: Vec<String> = std::fs::read_to_string(&opened)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    depths.sort();

    assert_eq!(
        (reopened, depths),
        // The child opening and reopening, and the parent opening.
        (Some(held), ["1", "1", "unset"].map(str::to_owned).to_vec()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session under a limit, whose files are away while the daemon
// checks for deleted sessions, as in a folder moved for a minute or restored
// from a backup, leaves the job list, and once they are back a person's
// attach, whose environment carries no limit, reopens it under its limit.
// Owner: daemon job records, session grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_whose_files_were_away_keeps_its_limit() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon_with("tool-call", &UNLOAD_SOON).await;
    let held = limited_to_the_workspace(&sandbox, 1);
    let parent = open(&sandbox, &client, sandbox.client_environment(), None, None).await;
    let child = open(
        &sandbox,
        &client,
        sandbox.client_environment(),
        Some(&parent),
        Some(held.clone()),
    )
    .await;
    seen_in_a_turn(&sandbox, &client, &child, Some(held.clone())).await;
    sandbox.wait_unloaded(&child, /*times*/ 1).await;
    let files = sandbox.session_dir(&child).expect("the child is saved");
    let away = sandbox.isolated.home.join("away");

    std::fs::rename(&files, &away).unwrap();
    // Asked to delete a session nothing is saved under, the daemon checks.
    client
        .request::<SessionDelete>(&SessionDeleteParams {
            session: SessionId::new(rho_sdk::SessionId::new().as_str()),
            unless_attached: false,
            work: DeleteWork::Refuse,
        })
        .await
        .unwrap_err();
    sandbox
        .poll_until("the job to leave the list", async || {
            let listed = client
                .request::<JobList>(&JobListParams::default())
                .await
                .unwrap();
            let gone = listed
                .jobs
                .iter()
                .all(|job| job.session.as_ref() != Some(&child));
            gone.then_some(())
        })
        .await;
    std::fs::rename(&away, &files).unwrap();
    let (person, _notifications) = sandbox.connect_following().await;
    person
        .request::<SessionAttach>(&SessionAttachParams {
            session: child.clone(),
            after: None,
            environment: sandbox.client_environment(),
            setup: SessionSetup::default(),
        })
        .await
        .unwrap();

    let reopened = job_of(&client, &child).await;
    assert_eq!(
        (reopened.grant, reopened.grant_limit),
        (Some(held.clone()), Some(held)),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: the mode a session's new asks for is held to what a mode change
// on an open session may set, for each caller on this machine: a person's
// client, under no limit, gets any mode its runtime takes, as a mode
// change sets any, and one rho's loop does not take, Auto with no
// classifier model, fails the open; a caller under a grant capped at a
// mode, as session control passes down a line of sessions a linked machine
// started, gets none above the cap, and neither does a session that a
// capped session starts, which opens under its parent's grant; a mode
// within the cap opens. A refused open opens nothing.
// Owner: daemon session new (grant mode cap).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mode_asked_for_on_open_is_held_to_the_grants_cap() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let capped = SessionGrant {
        max_permission_mode: Some(PermissionMode::AllowEdits),
        ..limited_to_the_workspace(&sandbox, 0)
    };
    let open_in = |parent: Option<SessionId>, grant: Option<SessionGrant>, mode| {
        let query = SessionNewQuery::from(SessionNewParams {
            cwd: sandbox.workspace.clone(),
            environment: sandbox.client_environment(),
            agent: None,
            setup: SessionSetup::default(),
            parent,
            grant,
            worktree: false,
        })
        .permission_mode(mode);
        let client = &client;
        async move {
            client
                .request::<SessionNewQueried>(&query)
                .await
                .map(|opened| opened.options.permission_mode.current)
                .map_err(|error| error.error_code())
        }
    };
    let parent = open(
        &sandbox,
        &client,
        sandbox.client_environment(),
        /*parent*/ None,
        Some(capped.clone()),
    )
    .await;

    let opened = [
        open_in(
            /*parent*/ None,
            /*grant*/ None,
            PermissionMode::Bypass,
        )
        .await,
        open_in(
            /*parent*/ None,
            /*grant*/ None,
            PermissionMode::Auto,
        )
        .await,
        open_in(
            /*parent*/ None,
            Some(capped.clone()),
            PermissionMode::Bypass,
        )
        .await,
        open_in(
            /*parent*/ None,
            Some(capped),
            PermissionMode::AllowEdits,
        )
        .await,
        open_in(Some(parent), /*grant*/ None, PermissionMode::Bypass).await,
    ];
    let jobs = client
        .request::<JobList>(&JobListParams::default())
        .await
        .unwrap()
        .jobs
        .len();

    let above_the_cap = Err(Some(ErrorCode::InvalidParams));
    assert_eq!(
        (opened, jobs),
        (
            [
                Ok(PermissionMode::Bypass),
                Err(Some(ErrorCode::SessionOpenFailed)),
                above_the_cap,
                Ok(PermissionMode::AllowEdits),
                above_the_cap,
            ],
            3,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a default above the grant's cap need not be runnable.
// Owner: daemon session new (grant mode cap).
#[tokio::test]
async fn a_plan_cap_takes_effect_before_checking_default_auto() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("auto");
    let client = sandbox.start_daemon("tool-call").await;
    let opened = client
        .request::<SessionNew>(&SessionNewParams {
            grant: Some(SessionGrant {
                max_permission_mode: Some(PermissionMode::Plan),
                ..limited_to_the_workspace(&sandbox, 0)
            }),
            ..sandbox.new_session_params(sandbox.client_environment())
        })
        .await
        .unwrap();
    assert_eq!(opened.options.permission_mode.current, PermissionMode::Plan);
}
