//! `rho/runtime/login`: the sign-in of a runtime's agent, Claude Code's or
//! Antigravity's, which the daemon runs when a person asks for it from a
//! client, and relays to that client as it relays a provider's login
//! (`logins.rs`).
//!
//! The daemon runs the agent's own sign-in over pipes. It reads the link
//! the agent prints and sends it as the login's prompt, writes the code the
//! person pasted (`rho/runtime/login_code`) to the agent, and takes the
//! agent's exit as the end. The agent keeps the sign-in where the sessions
//! of that client look for it, so rho stores nothing.
//!
//! What the agent prints is no stable interface, so the daemon reads only
//! two things in it: the link, and that Claude Code wants the code again.
//! An agent that prints something else runs into a deadline, and the person
//! is told to sign in from a terminal.
//!
//! The link and the code are secrets, and the agent's output may hold
//! either, so none of it is logged or quoted, at any level.
//!
//! However a login ends, its agent has ended and what it started has been
//! killed before the login's place is free and its client hears of the end.
//! A stopping daemon waits for that ([`Logins::agents_stopped`]). Only a
//! daemon that is itself killed leaves one: Claude Code goes on once its
//! input closes.

use std::{
    process::{ExitStatus, Stdio},
    sync::Arc,
    time::Duration,
};

use rho_protocol::{
    login_relay, ErrorCode, LoginId, LoginOutcome, LoginPrompt, LoginRelay, LoginStream, RpcError,
    RuntimeLoginCodeParams, RuntimeLoginCodeResponse, RuntimeLoginParams, RuntimeLoginResponse,
};
use rho_sdk::CancellationToken;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _},
    process::{ChildStderr, ChildStdin, ChildStdout},
    sync::oneshot,
};

use super::{
    logins::{conclude, until_stopped, FromClient, LoginKey, Logins, Slot, Unfinished},
    machine::failed,
    sessions::session_environment,
};
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    ambient::Ambient,
    antigravity_runtime::{self, auth::AntigravityProbeError},
    claude_runtime,
    cli_runtime::{CliExecutable, OwnedChild},
    runtime_sign_in::SignIn,
};

/// How long an agent may take to print its link.
//
// Tripwire: Claude Code 2.1.355 took 0.21 to 0.26 s and agy 1.6.2 0.08 to
// 0.27 s here (2026-12-22, 5 runs each or more). 30 s also fits a cold
// start on a slow disk or a virus scanner's first read of the program.
const LINK_DEADLINE: Duration = Duration::from_secs(30);

/// How long a login waits for its person to paste the code.
//
// Tripwire: it frees the login, which keeps an upgrade waiting, from a
// person who walked away. Twice the 15 min GitHub gives a device code.
const CODE_DEADLINE: Duration = Duration::from_secs(30 * 60);

/// How long an agent may take over a code.
//
// Tripwire: both took 0.5 s or less with a service on the same machine
// (2026-12-22): one request to exchange the code, and up to two after it.
// 60 s fits those over a bad link, and ends an agent that asks again in
// words rho does not know.
const ANSWER_DEADLINE: Duration = Duration::from_secs(60);

/// The longest line read for a link. What was read of a longer one is
/// dropped, so an agent that never ends its line takes no more memory.
//
// agy's link, the longer, is under 1 KiB.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// What rho knows of how an agent signs in.
struct AgentLogin {
    sign_in: SignIn,
    program: CliExecutable,
    /// The service's hosts: a link to one, or to a name under one, is the
    /// sign-in's.
    hosts: &'static [&'static str],
    /// What the line holds that asks for the code again, for an agent that
    /// does.
    asks_again: Option<&'static str>,
}

impl AgentLogin {
    /// The sign-in of the agent sessions on `runtime` run from
    /// `environment`, found as they find it.
    fn find(runtime: rho_protocol::AgentRuntime, environment: &Ambient) -> Result<Self, RpcError> {
        let not_served = || {
            RpcError::new(
                ErrorCode::InvalidParams,
                "this daemon can only sign in the agents of the runtimes `claude-cli` and `antigravity`",
            )
        };
        let sign_in = AgentRuntime::try_from(runtime)
            .ok()
            .and_then(SignIn::of)
            .ok_or_else(not_served)?;
        match sign_in {
            SignIn::ClaudeCode => Ok(Self {
                sign_in,
                program: claude_runtime::executable::resolve(environment)
                    .map_err(|missing| failed(missing.to_string()))?,
                hosts: &["claude.ai", "claude.com", "anthropic.com"],
                // "That doesn't look like the full code. Copy all of it, …"
                asks_again: Some("the full code"),
            }),
            SignIn::Antigravity => Ok(Self {
                sign_in,
                program: antigravity_runtime::executable::resolve(environment)
                    .map_err(|missing| failed(missing.to_string()))?,
                hosts: &["accounts.google.com"],
                asks_again: None,
            }),
            SignIn::Kiro => Err(not_served()),
        }
    }

    /// Refuses an agent known to be too old to sign in this way, saying how
    /// to update it. One that does not tell its version may try.
    async fn check_version(&self, environment: &Ambient) -> Result<(), RpcError> {
        match self.sign_in {
            SignIn::ClaudeCode | SignIn::Kiro => Ok(()),
            SignIn::Antigravity => {
                match antigravity_runtime::auth::supported_version(&self.program, environment).await
                {
                    Err(error @ AntigravityProbeError::TooOld { .. }) => {
                        Err(failed(error.to_string()))
                    }
                    // Another error may quote the program.
                    Ok(_) | Err(_) => Ok(()),
                }
            }
        }
    }

    fn runtime(&self) -> AgentRuntime {
        self.sign_in.runtime()
    }

    /// The first link in `line` to the agent's own service. Another is
    /// never passed on: the client opens what it gets.
    fn link_in(&self, line: &str) -> Option<String> {
        line.split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|word| word.starts_with("https://"))
            .filter_map(|word| url::Url::parse(word).ok())
            .find(|url| {
                let plain =
                    url.port().is_none() && url.username().is_empty() && url.password().is_none();
                plain
                    && url.host_str().is_some_and(|host| {
                        self.hosts.iter().any(|own| {
                            host.strip_suffix(own)
                                .is_some_and(|under| under.is_empty() || under.ends_with('.'))
                        })
                    })
            })
            // As parsed, so what the client opens is what was checked.
            .map(String::from)
    }

    fn asks_again_in(&self, line: &str) -> bool {
        self.asks_again.is_some_and(|words| line.contains(words))
    }

    fn failed(&self, why: Failure) -> LoginOutcome {
        let agent = self.runtime().display_name();
        let why = match why {
            Failure::NoLink => format!("{agent} gave no sign-in link that rho can read"),
            Failure::NoCode => format!(
                "no code came within {} minutes, so rho stopped the sign-in",
                CODE_DEADLINE.as_secs() / 60
            ),
            Failure::EndedEarly => format!("{agent} ended before it had a code"),
            Failure::Refused => {
                format!("{agent} did not accept the code, or could not check it with its service")
            }
            Failure::NoAnswer => format!(
                "{agent} did not finish within {} s of getting the code",
                ANSWER_DEADLINE.as_secs()
            ),
            Failure::KeptNothing => {
                format!("{agent} took the code but still says it is signed out")
            }
        };
        LoginOutcome::Failed {
            message: format!(
                "could not sign in to {agent}: {why}. Try again, or run `{}` in a terminal on the machine it runs on",
                self.sign_in.command(&self.program)
            ),
        }
    }
}

/// Why a sign-in failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    /// The agent ended, or its deadline passed, without a link of its
    /// service's.
    NoLink,
    /// The person pasted none in time.
    NoCode,
    /// The agent gave up while it waited for the code.
    EndedEarly,
    /// The agent took the code and failed.
    Refused,
    /// The agent took the code and neither ended nor asked again in time.
    NoAnswer,
    /// The agent said it succeeded, then that nobody is signed in.
    KeptNothing,
}

/// Starts `params`' sign-in in a task of its own, which relays it to the
/// stream this returns.
pub(super) async fn start(
    logins: &Arc<Logins>,
    params: RuntimeLoginParams,
) -> Result<(RuntimeLoginResponse, LoginStream), RpcError> {
    let environment = session_environment(&params.environment)?;
    let login = AgentLogin::find(params.runtime, &environment)?;
    tokio::select! {
        checked = login.check_version(&environment) => checked?,
        // A stop does not wait for the answer; the claim below refuses.
        () = logins.stopping() => {}
    }
    let id = LoginId::new(uuid::Uuid::new_v4().to_string());
    let cancel = CancellationToken::new();
    let slot = logins.claim(LoginKey::Runtime(login.runtime()), &id, &cancel)?;
    let agent = Agent::start(&login, &environment)?;
    let (relay, stream) = login_relay();
    tracing::info!(target: "rho_coding_agent::app::daemon_host::runtime_logins", runtime = login.runtime().as_str(), "sign-in started");
    tokio::spawn(run(
        login,
        agent,
        environment,
        Arc::clone(logins),
        slot,
        cancel,
        relay,
    ));
    Ok((RuntimeLoginResponse::new(id), stream))
}

/// Hands the code of `params` to the sign-in that waits for it.
pub(super) fn hand_code(
    logins: &Logins,
    params: RuntimeLoginCodeParams,
) -> Result<RuntimeLoginCodeResponse, RpcError> {
    // The agent reads one line. Node.js ends one at U+2028 and U+2029 too,
    // which are no control characters.
    let ends_line = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if params.code.trim().is_empty() || params.code.contains(ends_line) {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            "the code must be one line, without control characters, and not blank",
        ));
    }
    logins.hand_code(params)
}

/// Runs one sign-in to its end and tells its client how it ended, once the
/// agent has ended and what it started has been killed.
async fn run(
    login: AgentLogin,
    mut agent: Agent,
    environment: Ambient,
    logins: Arc<Logins>,
    slot: Slot,
    cancel: CancellationToken,
    relay: LoginRelay,
) {
    let signing_in = until_stopped(&cancel, &relay, async {
        converse(&login, &mut agent, &logins, &relay)
            .await
            .map_err(|why| login.failed(why))
    });
    let waited = tokio::select! {
        biased;
        waited = signing_in => waited,
        // As soon as the stop is asked for: Claude Code goes on without the
        // daemon, even once its input closes.
        () = logins.stopping() => Err(Unfinished::DaemonStops),
    };
    agent.end().await;
    let subject = format!("runtime:{}", login.runtime().as_str());
    conclude(slot, relay, &subject, waited, async |()| {
        // Whether the agent says nobody is signed in all the same. Neither a
        // cancel nor the daemon's stop waits for the question, or
        // undoes the sign-in, which is over.
        let kept_nothing = tokio::select! {
            kept_nothing = login.sign_in.is_known_missing(&login.program, &environment) => kept_nothing,
            () = cancel.cancelled() => false,
            () = logins.stopping() => false,
        };
        match kept_nothing {
            true => Err(login.failed(Failure::KeptNothing)),
            false => Ok(Vec::new()),
        }
    })
    .await;
}

/// Sends the agent's link to the client, and hands the agent the codes the
/// client sends back until it ends.
async fn converse(
    login: &AgentLogin,
    agent: &mut Agent,
    logins: &Logins,
    relay: &LoginRelay,
) -> Result<(), Failure> {
    let url = agent.link(login).await?;
    tracing::debug!(target: "rho_coding_agent::app::daemon_host::runtime_logins",
        runtime = login.runtime().as_str(),
        "the agent gave its sign-in link"
    );
    let name = login.runtime().display_name();
    let mut instruction = format!("Sign in to {name} on this page, then paste the code it gives.");
    loop {
        let (sender, code) = oneshot::channel();
        // Before the prompt, which a client may answer at once.
        logins.take_from_client(
            &LoginKey::Runtime(login.runtime()),
            FromClient::Code(sender),
        );
        relay.prompt(LoginPrompt {
            url: url.clone(),
            user_code: None,
            url_with_code: None,
            instruction,
        });
        let handed = async {
            tokio::select! {
                // First, so an agent that never stops printing cannot keep
                // the code from being seen.
                biased;
                Ok(code) = code => Ok(code),
                // The agent may finish without a code, as when its own page
                // reaches it.
                success = agent.ended() => Err(success),
            }
        };
        let code = match tokio::time::timeout(CODE_DEADLINE, handed).await {
            Ok(Ok(code)) => code,
            Ok(Err(/*success*/ true)) => return Ok(()),
            Ok(Err(/*success*/ false)) => return Err(Failure::EndedEarly),
            Err(_) => return Err(Failure::NoCode),
        };
        match agent.answer(login, &code).await? {
            Answer::SignedIn => return Ok(()),
            Answer::AsksAgain => {
                instruction = format!(
                    "That was not the whole code. Copy all of it from the page, then paste it again. {name} is still waiting."
                );
            }
        }
    }
}

/// What an agent made of a code.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    SignedIn,
    AsksAgain,
}

/// What an agent did next.
enum Next {
    Printed(String),
    /// Whether it ended with success.
    Ended(bool),
}

/// An agent signing in, in a process tree of its own.
struct Agent {
    child: OwnedChild,
    stdin: Option<ChildStdin>,
    stdout: Lines<ChildStdout>,
    stderr: Lines<ChildStderr>,
}

impl Agent {
    /// Starts `login` with `environment`, as a session's agent starts.
    fn start(login: &AgentLogin, environment: &Ambient) -> Result<Self, RpcError> {
        let could_not = |why: String| {
            failed(format!(
                "could not start {}'s sign-in: {why}",
                login.runtime().display_name()
            ))
        };
        let mut command = login
            .program
            .try_command(login.sign_in.login_args())
            .map_err(|error| could_not(error.to_string()))?;
        environment.apply_full(&mut command);
        command
            // The client opens the link, so the agent opens no browser here.
            // It takes both: agy opens none over SSH, whatever `BROWSER`
            // says, and Claude Code opens one there all the same unless
            // `BROWSER` names no program (measured on Linux, macOS and
            // Windows with 2.1.355 and 1.6.2).
            .env("SSH_CONNECTION", "127.0.0.1 1 127.0.0.1 22")
            .env("BROWSER", "none")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = OwnedChild::spawn(command).map_err(|error| could_not(error.to_string()))?;
        Ok(Self {
            stdin: child.stdin(),
            stdout: Lines::of(child.stdout()),
            stderr: Lines::of(child.stderr()),
            child,
        })
    }

    /// The link the agent prints.
    async fn link(&mut self, login: &AgentLogin) -> Result<String, Failure> {
        let printed = async {
            loop {
                match self.next().await {
                    Next::Printed(line) => {
                        if let Some(url) = login.link_in(&line) {
                            return Ok(url);
                        }
                    }
                    Next::Ended(_) => return Err(Failure::NoLink),
                }
            }
        };
        tokio::time::timeout(LINK_DEADLINE, printed)
            .await
            .unwrap_or(Err(Failure::NoLink))
    }

    /// Writes `code` to the agent and waits for what it makes of it.
    async fn answer(&mut self, login: &AgentLogin, code: &str) -> Result<Answer, Failure> {
        let answered = async {
            if let Some(stdin) = &mut self.stdin {
                // An agent that no longer reads says so by how it ends.
                let _ = stdin.write_all(format!("{code}\n").as_bytes()).await;
                let _ = stdin.flush().await;
            }
            loop {
                match self.next().await {
                    Next::Printed(line) if login.asks_again_in(&line) => {
                        return Ok(Answer::AsksAgain);
                    }
                    Next::Printed(_) => {}
                    Next::Ended(true) => return Ok(Answer::SignedIn),
                    Next::Ended(false) => return Err(Failure::Refused),
                }
            }
        };
        tokio::time::timeout(ANSWER_DEADLINE, answered)
            .await
            .unwrap_or(Err(Failure::NoAnswer))
    }

    /// Resolves once the agent ended, with whether it succeeded, reading
    /// what it prints until then so it never waits on a full pipe.
    async fn ended(&mut self) -> bool {
        loop {
            if let Next::Ended(success) = self.next().await {
                return success;
            }
        }
    }

    /// The next line the agent prints, or its end.
    async fn next(&mut self) -> Next {
        tokio::select! {
            // What it printed before it ended comes first.
            biased;
            line = self.stdout.next() => Next::Printed(line),
            line = self.stderr.next() => Next::Printed(line),
            status = self.child.wait() => Next::Ended(status.is_ok_and(|status| ExitStatus::success(&status))),
        }
    }

    /// Ends whatever still runs of the agent: asks its process tree to
    /// stop, then kills what is left, since Claude Code goes on when only
    /// its adapter is killed.
    async fn end(mut self) {
        self.child.terminate().await;
    }
}

/// The lines a pipe gives.
struct Lines<R> {
    /// `None` once it closed.
    pipe: Option<R>,
    read: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    fn of(pipe: Option<R>) -> Self {
        Self {
            pipe,
            read: Vec::new(),
        }
    }

    /// The next whole line, or never once the pipe closed. Dropping it
    /// loses nothing that was read.
    async fn next(&mut self) -> String {
        loop {
            if let Some(end) = self.read.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.read.drain(..=end).collect();
                return String::from_utf8_lossy(&line).into_owned();
            }
            if self.read.len() > MAX_LINE_BYTES {
                self.read.clear();
            }
            let Some(pipe) = &mut self.pipe else {
                return std::future::pending().await;
            };
            if !matches!(pipe.read_buf(&mut self.read).await, Ok(1..)) {
                self.pipe = None;
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "runtime_logins_tests.rs"]
mod tests;
