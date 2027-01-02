//! The sign-in of Claude Code or Antigravity that the daemon runs for a
//! client, through the real binary and its socket, with stand-ins for their
//! programs that print and read what the real ones were seen to
//! (Claude Code 2.1.355 and agy 1.6.2).

use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AuthLoginCancel, RuntimeLogin, RuntimeLoginCode},
    AgentRuntime, AuthLoginCancelParams, AuthLoginFinishedParams, Client, ClientEnvironment,
    DaemonNotification, ErrorCode, LoginId, LoginOutcome, LoginPrompt, Notifications,
    RuntimeLoginCodeParams, RuntimeLoginParams,
};

use super::{
    sessions::{Sandbox, DEADLINE},
    tools::running,
};

const CLAUDE_LINK: &str = "https://claude.com/cai/oauth/authorize?code=true&state=SECRET-LINK";
const AGY_LINK: &str = "https://accounts.google.com/o/oauth2/auth?state=SECRET-LINK";
/// The code Claude Code's stand-in accepts.
const CLAUDE_CODE: &str = "SECRET-CODE#good";
/// The code agy's stand-in accepts.
const AGY_CODE: &str = "SECRET-CODE-good";

/// Claude Code from its link on: it asks again for a code without a `#`,
/// and quotes one it refuses.
const CLAUDE_READS_CODES: &str = r#"printf 'Paste code here if prompted > '
while read -r code; do
  case "$code" in
    'SECRET-CODE#good') echo 'Login successful.'; exit 0 ;;
    *'#'*) echo "Couldn't log in: $code" >&2; exit 1 ;;
    *) echo "That doesn't look like the full code. Copy all of it, including the # in the middle." >&2 ;;
  esac
done"#;
/// The same of agy, which takes any code to its service.
const AGY_READS_CODES: &str = r#"read -r code
[ "$code" = SECRET-CODE-good ] && { echo 'Logged in.'; exit 0; }
echo "couldn't log in: token exchange failed: $code"
exit 1"#;

/// The agents' programs one client finds, on a `PATH` that holds nothing of
/// the developer's, so no test reaches a real sign-in.
struct Agents {
    dir: PathBuf,
    environment: ClientEnvironment,
}

impl Agents {
    /// In the folder `name` beside the workspace. Each agent notes its own
    /// process and that of a child it starts, which holds its output open.
    /// `claude` and `agy` are what each does then.
    fn new(sandbox: &Sandbox, name: &str, claude: &str, agy: &str) -> Self {
        let dir = sandbox.workspace.parent().unwrap().join(name);
        let path = format!("{}:/usr/bin:/bin", dir.display());
        let agents = Self {
            environment: sandbox
                .client_environment()
                .into_iter()
                .filter(|(name, _)| name != "PATH")
                .chain([("PATH".to_owned(), path)])
                .collect(),
            dir,
        };
        let starts = format!(
            "tail -f /dev/null &\necho $$ $! >> '{}'",
            agents.dir.join("processes").display()
        );
        // Claude Code opens a browser unless `BROWSER` names no program, agy
        // unless it runs over SSH.
        let browser = agents.dir.join("browser");
        agents.program(
            "claude-agent-acp",
            &format!(
                "[ \"$*\" = '--cli auth login --claudeai' ] || exec '{status}'\ncommand -v \"${{BROWSER:-sh}}\" > '{browser}' && exit 9\n{starts}\n{claude}",
                status = agents.dir.join("status").display(),
                browser = browser.display(),
            ),
        );
        agents.says_signed_in(true);
        agents.program("version", "echo 1.6.2");
        agents.program(
            "agy",
            &format!(
                "[ \"$*\" = --version ] && exec '{version}'\n[ \"$*\" = 'acp --login' ] || exit 8\n[ -n \"$SSH_CONNECTION\" ] || exit 9\n{starts}\n{agy}",
                version = agents.dir.join("version").display(),
            ),
        );
        agents
    }

    /// Both as they work, each printing its link.
    fn working(sandbox: &Sandbox) -> Self {
        Self::new(
            sandbox,
            "agents",
            &format!(
                "echo \"If the browser didn't open, visit: {CLAUDE_LINK}\"\n{CLAUDE_READS_CODES}"
            ),
            &format!("echo '{AGY_LINK}'\n{AGY_READS_CODES}"),
        )
    }

    /// What Claude Code answers a question about its sign-in with.
    fn says_signed_in(&self, signed_in: bool) {
        self.program("status", &format!("echo '{{\"loggedIn\":{signed_in}}}'"));
    }

    fn program(&self, name: &str, body: &str) {
        std::fs::create_dir_all(&self.dir).unwrap();
        let path = self.dir.join(name);
        rho_tui_pty::write_program(&path, &format!("#!/bin/sh\n{body}\n"));
    }

    /// Waits until none of the processes the agents noted runs, and says how
    /// many they noted. One was told to die by the time a sign-in's end is
    /// told, but the system may still be ending it.
    async fn all_ended(&self, sandbox: &Sandbox) -> usize {
        sandbox
            .poll_until("the agents' processes to end", async || {
                let (noted, running) = self.processes();
                running.is_empty().then_some(noted)
            })
            .await
    }

    /// How many processes the agents noted, and which still run.
    fn processes(&self) -> (usize, Vec<libc::pid_t>) {
        let noted = std::fs::read_to_string(self.dir.join("processes")).unwrap_or_default();
        let noted: Vec<libc::pid_t> = noted
            .split_whitespace()
            .map(|pid| pid.parse().unwrap())
            .collect();
        (
            noted.len(),
            noted.into_iter().filter(|pid| running(*pid)).collect(),
        )
    }
}

/// Starts a sign-in; its id, or the error code that refused it.
async fn start(
    client: &Client,
    runtime: AgentRuntime,
    agents: &Agents,
) -> Result<LoginId, Option<ErrorCode>> {
    client
        .request::<RuntimeLogin>(&RuntimeLoginParams::new(
            runtime,
            agents.environment.clone(),
        ))
        .await
        .map(|response| response.login)
        .map_err(|error| error.error_code())
}

/// Hands `code` over; the error code when it was refused.
async fn hand(client: &Client, login: &LoginId, code: &str) -> Result<(), Option<ErrorCode>> {
    client
        .request::<RuntimeLoginCode>(&RuntimeLoginCodeParams::new(login.clone(), code))
        .await
        .map(drop)
        .map_err(|error| error.error_code())
}

async fn next(notifications: &mut Notifications) -> DaemonNotification {
    tokio::time::timeout(DEADLINE, notifications.recv())
        .await
        .expect("the daemon relays the sign-in")
        .expect("the connection stays open")
}

async fn next_prompt(notifications: &mut Notifications, login: &LoginId) -> LoginPrompt {
    match next(notifications).await {
        DaemonNotification::LoginPrompt(params) if &params.login == login => params.prompt,
        other => panic!("expected login {login}'s prompt, got {other:?}"),
    }
}

async fn end(notifications: &mut Notifications, login: &LoginId) -> LoginOutcome {
    match next(notifications).await {
        DaemonNotification::LoginFinished(AuthLoginFinishedParams {
            login: ended,
            outcome,
        }) if &ended == login => outcome,
        other => panic!("expected login {login}'s end, got {other:?}"),
    }
}

/// The message of a sign-in that failed.
fn failure(outcome: LoginOutcome) -> String {
    match outcome {
        LoginOutcome::Failed { message } => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

// Covers: a client signs in either agent: it gets the agent's link, a code
// that is not one line is refused without ending the login, an incomplete
// one brings the same link again with another instruction, and the whole one
// ends it with success. Meanwhile a second client is refused as busy for
// that runtime only, a code nobody waits for is refused, and no agent opens
// a browser on the daemon's machine. No process of an agent's is left.
// Owner: daemon runtime logins (daemon_host/runtime_logins.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_signs_in_a_runtimes_agent() {
    let sandbox = Sandbox::new();
    let agents = Agents::working(&sandbox);
    drop(sandbox.start_daemon("fixed").await);
    let (claude, mut on_claude) = sandbox.connect_following().await;
    let (agy, mut on_agy) = sandbox.connect_following().await;

    let claude_login = start(&claude, AgentRuntime::ClaudeCli, &agents)
        .await
        .unwrap();
    let first = next_prompt(&mut on_claude, &claude_login).await;
    let busy = start(&agy, AgentRuntime::ClaudeCli, &agents).await;
    let logout = rho_protocol::RuntimeLogoutParams::new(
        AgentRuntime::ClaudeCli,
        agents.environment.clone(),
        "person@example.test".to_owned(),
    );
    assert_eq!(
        agy.request::<rho_protocol::methods::RuntimeLogout>(&logout)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::LoginBusy)
    );
    let agy_login = start(&agy, AgentRuntime::Antigravity, &agents)
        .await
        .unwrap();
    let agy_prompt = next_prompt(&mut on_agy, &agy_login).await;
    let refused = [
        hand(&claude, &claude_login, "SECRET-CODE\n#good").await,
        hand(&claude, &claude_login, " ").await,
        hand(&claude, &LoginId::new("no-such-login"), CLAUDE_CODE).await,
    ];

    hand(&claude, &claude_login, "SECRET-CODE").await.unwrap();
    let again = next_prompt(&mut on_claude, &claude_login).await;
    hand(&claude, &claude_login, CLAUDE_CODE).await.unwrap();
    let claude_end = end(&mut on_claude, &claude_login).await;
    hand(&agy, &agy_login, AGY_CODE).await.unwrap();
    let agy_end = end(&mut on_agy, &agy_login).await;
    let ended = agents.all_ended(&sandbox).await;

    assert_eq!(
        (
            (first.url.as_str(), first.user_code.as_deref()),
            (agy_prompt.url.as_str(), agy_prompt.user_code.as_deref()),
            (again.url.as_str(), again.instruction != first.instruction),
            busy,
            refused,
            (claude_end, agy_end),
            ended,
            hand(&claude, &claude_login, CLAUDE_CODE).await,
        ),
        (
            (CLAUDE_LINK, None),
            (AGY_LINK, None),
            (CLAUDE_LINK, true),
            Err(Some(ErrorCode::LoginBusy)),
            [
                Err(Some(ErrorCode::InvalidParams)),
                Err(Some(ErrorCode::InvalidParams)),
                Err(Some(ErrorCode::LoginNotFound)),
            ],
            (
                LoginOutcome::Succeeded {
                    refreshed: Vec::new()
                },
                LoginOutcome::Succeeded {
                    refreshed: Vec::new()
                }
            ),
            4,
            Err(Some(ErrorCode::LoginNotFound)),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a sign-in whose agent refuses the code, gives no link, gives only
// links to other hosts, or says after its success that nobody is signed in,
// fails with a message that names the command to run and quotes nothing of
// the agent's, with none of its processes left. A runtime that has no
// sign-in of its own, and one whose program is missing or too old, start
// none.
// Owner: daemon runtime logins (daemon_host/runtime_logins.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_sign_in_says_what_to_run() {
    let sandbox = Sandbox::new();
    drop(sandbox.start_daemon("fixed").await);
    let (client, mut notifications) = sandbox.connect_following().await;
    let claude = "claude-agent-acp --cli auth login --claudeai";
    let working = format!("echo '{CLAUDE_LINK}'\n{CLAUDE_READS_CODES}");
    let elsewhere = "echo 'visit: https://claude.com.example.net/SECRET-LINK'; exit 1";
    // Whether Claude Code is asked on macOS depends on the machine's Keychain.
    let signed_out = (!cfg!(target_os = "macos")).then_some((
        "signed-out",
        working.as_str(),
        Some(CLAUDE_CODE),
        false,
    ));
    let cases = [
        ("refused", working.as_str(), Some("SECRET-CODE#bad"), true),
        ("no-link", "echo SECRET-LINK >&2; exit 0", None, true),
        ("elsewhere", elsewhere, None, true),
    ];
    for (name, body, code, signed_in) in cases.into_iter().chain(signed_out) {
        let agents = Agents::new(&sandbox, name, body, "exit 1");
        agents.says_signed_in(signed_in);
        let login = start(&client, AgentRuntime::ClaudeCli, &agents)
            .await
            .unwrap();
        if let Some(code) = code {
            next_prompt(&mut notifications, &login).await;
            hand(&client, &login, code).await.unwrap();
        }
        let message = failure(end(&mut notifications, &login).await);
        assert_eq!(
            (
                message.contains(claude),
                message.contains("SECRET"),
                agents.all_ended(&sandbox).await,
            ),
            (true, false, 2),
            "{name}: {message}"
        );
    }

    let agents = Agents::new(&sandbox, "missing", "exit 1", "exit 1");
    agents.program("version", "echo 1.4.9");
    let too_old = start(&client, AgentRuntime::Antigravity, &agents).await;
    std::fs::remove_file(agents.dir.join("agy")).unwrap();
    assert_eq!(
        (
            too_old,
            start(&client, AgentRuntime::Antigravity, &agents).await,
            start(&client, AgentRuntime::Devin, &agents).await,
        ),
        (
            Err(Some(ErrorCode::HostCallFailed)),
            Err(Some(ErrorCode::HostCallFailed)),
            Err(Some(ErrorCode::InvalidParams)),
        )
    );
}

// Covers: a cancel, the client's leaving and the daemon's restart, which on
// Unix keeps the daemon's children, each end the agent and what it started,
// one that ignores SIGTERM included, and a cancelled or left sign-in can be
// started again.
// Owner: daemon runtime logins (daemon_host/runtime_logins.rs, logins.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_sign_in_leaves_no_process_behind() {
    let sandbox = Sandbox::new();
    // The child every agent starts comes before the trap, so this one starts
    // another that ignores the signal too.
    let agents = Agents::new(
        &sandbox,
        "agents",
        &format!(
            "trap '' TERM\ntail -f /dev/null &\necho $! >> '{}'\necho '{CLAUDE_LINK}'\nwait",
            sandbox
                .workspace
                .parent()
                .unwrap()
                .join("agents/processes")
                .display()
        ),
        "exit 1",
    );
    drop(sandbox.start_daemon("fixed").await);

    let (client, mut notifications) = sandbox.connect_following().await;
    let login = start(&client, AgentRuntime::ClaudeCli, &agents)
        .await
        .unwrap();
    next_prompt(&mut notifications, &login).await;
    client
        .request::<AuthLoginCancel>(&AuthLoginCancelParams {
            login: login.clone(),
        })
        .await
        .unwrap();
    let cancelled = end(&mut notifications, &login).await;
    let after_cancel = agents.all_ended(&sandbox).await;

    let login = start(&client, AgentRuntime::ClaudeCli, &agents)
        .await
        .unwrap();
    next_prompt(&mut notifications, &login).await;
    let before_leaving = agents.processes().1.len();
    drop((client, notifications));
    agents.all_ended(&sandbox).await;

    let (client, mut notifications) = sandbox.connect_following().await;
    let login = sandbox
        .poll_until("the left sign-in to give up its place", async || {
            start(&client, AgentRuntime::ClaudeCli, &agents).await.ok()
        })
        .await;
    next_prompt(&mut notifications, &login).await;
    let before_restart = agents.processes().1.len();
    // Answers once the restarted daemon does.
    let restart = sandbox
        .rho("fixed")
        .args(["daemon", "restart"])
        .status()
        .unwrap();

    assert_eq!(
        (
            cancelled,
            after_cancel,
            (before_leaving, before_restart),
            restart.success(),
            agents.all_ended(&sandbox).await,
        ),
        (LoginOutcome::Cancelled, 3, (3, 3), true, 9,),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// The files under `dir` that hold `secret`, but for those in `except`.
fn holding(dir: &Path, except: &Path, secret: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let (path, kind) = (entry.path(), entry.file_type().unwrap());
        if path == except {
            continue;
        }
        if kind.is_dir() {
            found.extend(holding(&path, except, secret));
        } else if kind.is_file() {
            // One removed meanwhile holds nothing.
            let read = std::fs::read(&path).unwrap_or_default();
            if read.windows(secret.len()).any(|bytes| bytes == secret) {
                found.push(path);
            }
        }
    }
    found
}

// Covers: with the log at its most detailed, nothing the daemon writes in
// its home, its log included, holds the link, a code, or what an agent
// printed, for a sign-in that succeeds, one that is refused, and codes the
// daemon itself refuses.
// Owner: daemon runtime logins (daemon_host/runtime_logins.rs) and the
// connection that carries them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_daemon_writes_no_link_or_code_anywhere() {
    let sandbox = Sandbox::new();
    let agents = Agents::working(&sandbox);
    let mut rho = sandbox.rho("fixed");
    rho.env("RHO_LOG", "trace");
    let (mut daemon, client) = sandbox.spawn_daemon(rho, &[]).await;
    drop(client);
    let (client, mut notifications) = sandbox.connect_following().await;
    let mut outcomes = Vec::new();
    for (runtime, codes) in [
        (
            AgentRuntime::ClaudeCli,
            ["SECRET-CODE\u{7}", "SECRET-CODE", CLAUDE_CODE].as_slice(),
        ),
        (AgentRuntime::ClaudeCli, &["SECRET-CODE#bad"]),
        (AgentRuntime::Antigravity, &[AGY_CODE]),
        (AgentRuntime::Antigravity, &["SECRET-CODE-bad"]),
    ] {
        let login = start(&client, runtime, &agents).await.unwrap();
        next_prompt(&mut notifications, &login).await;
        for code in codes {
            let taken = hand(&client, &login, code).await.is_ok();
            if taken && *code == "SECRET-CODE" {
                next_prompt(&mut notifications, &login).await;
            }
        }
        outcomes.push(
            end(&mut notifications, &login).await
                == LoginOutcome::Succeeded {
                    refreshed: Vec::new(),
                },
        );
    }
    drop((client, notifications));
    let stop = sandbox
        .rho("fixed")
        .args(["daemon", "stop"])
        .status()
        .unwrap();
    daemon.wait().unwrap();

    let root = sandbox.workspace.parent().unwrap();
    let log = sandbox.isolated.daemon_log();
    assert_eq!(
        (
            outcomes,
            stop.success(),
            // The search looks where the daemon writes, at that detail.
            log.contains("DEBUG") && log.contains("rho/runtime/login_code"),
            holding(root, &agents.dir, b"SECRET"),
        ),
        (
            vec![true, false, true, false],
            true,
            true,
            Vec::<PathBuf>::new(),
        )
    );
}
