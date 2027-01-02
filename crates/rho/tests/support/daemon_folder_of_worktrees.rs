//! A session in a folder of worktrees rho made for it, one of each of
//! several repositories, through the real binary: it uses the project files
//! of the folder it was asked to open in, under the trust its client grants,
//! and a failed open leaves nothing of it.

use std::path::Path;

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionNewQueried, SessionReportRead},
    Client, ClientEnvironment, ClientError, SessionId, SessionNewParams, SessionNewQuery,
    SessionNewResponse, SessionReport, SessionReportData, SessionReportParams, SessionSetup,
};

use super::{
    git_repo::{git, init_repo},
    sessions::{settled_job, Sandbox},
};

/// The repositories in the sandbox's workspace, which is in none itself.
const REPOSITORIES: [&str; 2] = ["api", "web"];

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A `.rho/hooks.toml` in `folder` whose hook adds `word` to `log` before
/// each bash call.
fn write_hook(folder: &Path, word: &str, log: &Path) {
    let command = format!(
        "echo {word} >> '{}' && printf '{{\"version\": 1, \"decision\": \"continue\"}}'",
        log.display()
    );
    write(
        &folder.join(".rho/hooks.toml"),
        &format!(
            "version = 1\n\n[[hook]]\nid = \"{word}\"\non = \"before_tool_use\"\ntools = [\"bash\"]\ncommand = [\"/bin/sh\", \"-c\", {command:?}]\ntimeout = \"10s\"\n"
        ),
    );
}

/// A sandbox whose workspace holds [`REPOSITORIES`].
fn sandbox_of_repositories() -> Sandbox {
    let sandbox = Sandbox::new();
    for name in REPOSITORIES {
        let repository = sandbox.workspace.join(name);
        std::fs::create_dir(&repository).unwrap();
        init_repo(&repository);
    }
    sandbox
}

/// The client's environment, trusting projects' agents and hooks.
fn trusting(sandbox: &Sandbox) -> ClientEnvironment {
    let trust = ["RHO_TRUST_PROJECT_AGENTS", "RHO_TRUST_PROJECT_HOOKS"]
        .map(|name| (name.to_owned(), "1".to_owned()));
    let own = sandbox.isolated.command_env();
    own.into_iter().chain(trust).collect()
}

/// Opens a session as `agent` in new worktrees of [`REPOSITORIES`].
async fn open(
    sandbox: &Sandbox,
    client: &Client,
    agent: Option<&str>,
    environment: ClientEnvironment,
) -> Result<SessionNewResponse, ClientError> {
    let params = SessionNewParams {
        cwd: sandbox.workspace.clone(),
        environment,
        agent: agent.map(str::to_owned),
        setup: SessionSetup::default(),
        parent: None,
        grant: None,
        worktree: true,
    };
    let mut query = SessionNewQuery::new(params, /*runtime*/ None);
    query.worktree_repos = REPOSITORIES.map(str::to_owned).to_vec();
    client.request::<SessionNewQueried>(&query).await
}

/// Has `session` run a command, for its hooks to hear of.
async fn run(
    sandbox: &Sandbox,
    client: &Client,
    session: &SessionId,
    environment: ClientEnvironment,
) {
    let call = serde_json::json!({"id": "bash", "name": "bash", "arguments": {"command": "true"}});
    sandbox
        .prompt_tool_call_with_environment(client, session, &call, environment)
        .await;
    settled_job(sandbox, client, session).await;
}

/// The files `session`'s instructions were read from.
async fn instruction_files(client: &Client, session: &SessionId) -> Vec<std::path::PathBuf> {
    let params = SessionReportParams::new(session.clone(), SessionReport::Context);
    let read = client.request::<SessionReportRead>(&params).await.unwrap();
    let SessionReportData::Context(context) = read.report else {
        panic!("{:?}", read.report);
    };
    let parts = context.system_prompt.into_iter();
    parts.filter_map(|part| part.path).collect()
}

// Covers: a session in a folder of worktrees runs as an agent of the folder
// it was asked to open in, with that folder's AGENTS.md and hooks, also after
// a daemon restart, and never with those an agent wrote in the new folder,
// not even once it made that a repository, nor by a `rho run` in it, which
// can't know the folder it came from. A client that trusts no project's
// hooks runs none there. Otherwise a workspace's rules are lost as soon as a
// session works in worktrees, or a hook nobody trusted runs.
// Owner: daemon sessions in a folder of worktrees.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_of_worktrees_uses_the_files_of_the_folder_it_came_from() {
    let sandbox = sandbox_of_repositories();
    let workspace = &sandbox.workspace;
    let log = workspace.parent().unwrap().join("hooks.txt");
    let ran = || std::fs::read_to_string(&log).unwrap_or_default();
    write(&workspace.join("AGENTS.md"), "Say please.\n");
    let agent = "---\ndescription: Helps\n---\n\nDo the task.\n";
    write(&workspace.join(".agents/agents/helper.md"), agent);
    write_hook(workspace, "original", &log);
    let client = sandbox.start_daemon("tool-call").await;
    let trusting = || trusting(&sandbox);

    let opened = open(&sandbox, &client, Some("helper"), trusting()).await;
    let opened =
        opened.unwrap_or_else(|error| panic!("{error}\n{}", sandbox.isolated.daemon_log()));
    let folder = opened.worktree.expect("it works in new worktrees").path;
    run(&sandbox, &client, &opened.session, trusting()).await;
    let first = (instruction_files(&client, &opened.session).await, ran());

    git(&folder, &["init", "--quiet"]);
    write(&folder.join("AGENTS.md"), "Say nothing.\n");
    write_hook(&folder, "planted", &log);
    drop(client);
    let stopped = sandbox.rho("tool-call").args(["daemon", "stop"]).status();
    assert!(stopped.unwrap().success());
    let client = sandbox.start_daemon("tool-call").await;
    run(&sandbox, &client, &opened.session, trusting()).await;
    let reopened = (instruction_files(&client, &opened.session).await, ran());

    // A `.git` file says no more than a folder that rho made it a worktree.
    std::fs::remove_dir_all(folder.join(".git")).unwrap();
    let elsewhere = workspace.parent().unwrap().join("elsewhere.git");
    let separate = [
        "init",
        "--quiet",
        "--separate-git-dir",
        elsewhere.to_str().unwrap(),
    ];
    git(&folder, &separate);
    let call = serde_json::json!({"id": "bash", "name": "bash", "arguments": {"command": "true"}});
    let own = sandbox
        .rho("tool-call")
        .current_dir(&folder)
        .env("RHO_TRUST_PROJECT_HOOKS", "1")
        .args(["run", &call.to_string()])
        .status();
    assert!(own.unwrap().success());
    let untrusting = || sandbox.client_environment();
    let untrusted = open(&sandbox, &client, None, untrusting()).await.unwrap();
    run(&sandbox, &client, &untrusted.session, untrusting()).await;

    let files = vec![workspace.join("AGENTS.md")];
    assert_eq!(
        (first, reopened, ran()),
        (
            (files.clone(), "original\n".to_owned()),
            (files, "original\noriginal\n".to_owned()),
            "original\noriginal\n".to_owned(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a session that fails to open once its worktrees were made, as with
// an agent there is none of, leaves none of them, nor their branches.
// Otherwise each try leaves a checkout of every repository, gigabytes, that
// nobody was told how to remove.
// Owner: daemon session open (its worktrees).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_open_leaves_none_of_its_worktrees() {
    let sandbox = sandbox_of_repositories();
    let client = sandbox.start_daemon("fixed").await;

    let failed = open(&sandbox, &client, Some("nobody"), trusting(&sandbox)).await;

    let made = std::fs::read_dir(sandbox.isolated.rho_home().join("work/worktrees"));
    let left = REPOSITORIES.map(|name| {
        let repository = sandbox.workspace.join(name);
        let branches = git(&repository, &["branch", "--format=%(refname:short)"]);
        let worktrees = git(&repository, &["worktree", "list", "--porcelain"]);
        (branches, worktrees.matches("worktree ").count())
    });
    assert_eq!(
        (failed.is_err(), made.map_or(0, Iterator::count), left),
        (true, 0, REPOSITORIES.map(|_| ("main".to_owned(), 1))),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
