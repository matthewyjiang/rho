//! Runs an adapter: finds its program, gives it its environment, and runs
//! one process per call, in the user's home and with no shell.

// NEXT_MAJOR(config): remove adapter programs with `[forges]`; an extension answers the same questions (#3528).

use std::{
    fmt,
    path::PathBuf,
    process::ExitStatus,
    sync::Arc,
    time::{Duration, Instant},
};

use rho_protocol::{
    forge_adapter::{read_failure, AnswerError, FailureKind, OrLater},
    methods::FORGE_DEADLINE_SECS,
    ClientEnvironment,
};
use serde::{de::IgnoredAny, Serialize};
use tokio::process::Command;

use crate::forges::{AdapterConfig, ForgeProgram};
use rho_host_process::supervised_command::{supervised_output_capped, CappedError, OutputCaps};
use rho_host_process::user_login::{Origin, UserLogin};
use rho_other_agents::{
    ambient::Ambient,
    client_variables::ClientVariables,
    executable::{find_on, is_executable_file},
};

/// How long one call may take, as the format says.
pub(crate) const CALL_DEADLINE: Duration = Duration::from_secs(FORGE_DEADLINE_SECS);

/// The most bytes rho reads of one answer: a tripwire for a program that
/// prints without end. It is half the daemon's own limit on a message
/// (`MAX_LINE_BYTES`, 16 MiB), which a detail is sent to clients in.
///
/// Receipt (2026-12-21): a Gitea pull request with 120 checks answered
/// 11 KB, and GitHub's full details average 32 KB (812 KB for 25, see
/// `gh_query::DETAILS_PER_QUERY`), so this is over 250 of those.
pub(crate) const ANSWER_MAX_BYTES: usize = 8 << 20;

/// How much of the end of an adapter's stderr rho keeps, to say why a call
/// that printed no JSON failed. Only its last line is shown.
const STDERR_TAIL_BYTES: usize = 16 << 10;

/// What an adapter is run for: the last argument of its command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Describe,
    Branch,
    Summary,
    Detail,
    Diff,
    Status,
    Resolve,
    Act,
}

impl Verb {
    pub fn word(self) -> &'static str {
        match self {
            Self::Describe => "describe",
            Self::Branch => "branch",
            Self::Summary => "summary",
            Self::Detail => "detail",
            Self::Diff => "diff",
            Self::Status => "status",
            Self::Resolve => "resolve",
            Self::Act => "act",
        }
    }
}

/// Why an adapter gave no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AdapterFailed {
    pub kind: FailedAs,
    /// For people. It may be the adapter's own words, so it is never logged.
    pub message: String,
}

/// What kind of [`AdapterFailed`] it is, which logs name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailedAs {
    /// The program isn't there.
    NoProgram,
    /// The login environment lacks a variable the call needs.
    NoVariable,
    /// The program didn't start, or the login shell that finds it failed.
    NotStarted,
    /// It ran past `CALL_DEADLINE`, or rho didn't run it as the calls before
    /// it found the forge out of reach.
    TimedOut,
    /// It printed something that isn't the format's.
    BadAnswer,
    /// It said the forge has no such pull request.
    NotFound,
    /// It said it has no sign-in the forge takes.
    SignedOut,
    /// It said anything else.
    Failed,
}

impl fmt::Display for FailedAs {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoProgram => "no_program",
            Self::NoVariable => "no_variable",
            Self::NotStarted => "not_started",
            Self::TimedOut => "timed_out",
            Self::BadAnswer => "bad_answer",
            Self::NotFound => "not_found",
            Self::SignedOut => "signed_out",
            Self::Failed => "failed",
        })
    }
}

impl AdapterFailed {
    pub(super) fn new(kind: FailedAs, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// An answer that breaks a rule of the format.
    pub(super) fn bad_answer(verb: Verb, why: impl fmt::Display) -> Self {
        Self::new(
            FailedAs::BadAnswer,
            format!("The adapter's {} answer is wrong: {why}", verb.word()),
        )
    }
}

/// An adapter as its host's entry sets it up.
pub struct Adapter {
    host: String,
    config: AdapterConfig,
    login: Arc<UserLogin>,
}

impl Adapter {
    pub fn new(host: String, config: AdapterConfig, login: Arc<UserLogin>) -> Self {
        Self {
            host,
            config,
            login,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The program as its entry names it.
    pub fn named(&self) -> &ForgeProgram {
        &self.config.program
    }

    /// Finds the program and its variables in the login environment. When
    /// that lacks one, the login shell is asked anew, as the user may have
    /// just installed or set it. A shell that hung isn't.
    pub async fn ready(&self) -> Result<Ready<'_>, AdapterFailed> {
        let (environment, origin) = self.login.environment_and_origin().await;
        let ready = self.ready_in(&environment);
        if ready.is_ok() || origin != Origin::LoginShell {
            return ready.map_err(|failed| self.for_want_of_a_shell(failed, origin));
        }
        let finds = |environment: &ClientEnvironment| self.ready_in(environment).is_ok();
        let (environment, origin) = self.login.environment_finding(finds).await;
        self.ready_in(&environment)
            .map_err(|failed| self.for_want_of_a_shell(failed, origin))
    }

    /// `failed`, unless the login shell failed and what rho misses is
    /// something that shell finds: that says nothing about the adapter, so
    /// it is no definite answer, as one that ends a watch is.
    fn for_want_of_a_shell(&self, failed: AdapterFailed, origin: Origin) -> AdapterFailed {
        let by_path = failed.kind == FailedAs::NoProgram
            && !matches!(self.config.program, ForgeProgram::Named(_));
        if by_path || origin == Origin::LoginShell || self.login.account().is_none() {
            return failed;
        }
        let why = format!(
            "{} Your login shell gave rho no environment, so rho looked without it. Check the files that shell reads. If this stays, restart the daemon.",
            failed.message
        );
        AdapterFailed::new(FailedAs::NotStarted, why)
    }

    fn ready_in(&self, environment: &ClientEnvironment) -> Result<Ready<'_>, AdapterFailed> {
        let variables: ClientVariables = environment
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let environment = Ambient::Client(Arc::new(variables));
        let home = rho_other_agents::paths::home_dir_from_env(|name| environment.read_os(name))
            .filter(|home| home.is_absolute())
            .ok_or_else(|| {
                let why = "Your login environment names no home folder (HOME).";
                AdapterFailed::new(FailedAs::NoVariable, why)
            })?;
        let program = match &self.config.program {
            ForgeProgram::At(path) => Some(path.clone()).filter(|path| is_executable_file(path)),
            ForgeProgram::InHome(rest) => {
                Some(home.join(rest)).filter(|path| is_executable_file(path))
            }
            ForgeProgram::Named(name) => find_on(name, environment.path().as_deref()),
        };
        let program = program.ok_or_else(|| {
            let named = &self.config.program;
            let why = match named {
                ForgeProgram::Named(_) => {
                    format!("{named} isn't on the PATH your login shell sets.")
                }
                ForgeProgram::At(_) | ForgeProgram::InHome(_) => {
                    format!("There's no program at {named} that rho may run.")
                }
            };
            AdapterFailed::new(FailedAs::NoProgram, why)
        })?;
        let named = self
            .config
            .env_from_env
            .iter()
            .map(|(name, source)| match environment.read(source) {
                Some(value) => Ok((name.clone(), value)),
                None => Err(AdapterFailed::new(
                    FailedAs::NoVariable,
                    format!(
                        "{source} isn't set in your login environment, and the adapter needs it as {name}. Set it in a file your login shell reads."
                    ),
                )),
            })
            .collect::<Result<_, _>>()?;
        Ok(Ready {
            adapter: self,
            program,
            home,
            environment,
            named,
            rho_home: rho_host_process::child_env::rho_home(),
        })
    }
}

/// An adapter whose program and variables were found: it can be called.
pub struct Ready<'a> {
    adapter: &'a Adapter,
    pub program: PathBuf,
    /// The user's home, which it runs in.
    home: PathBuf,
    environment: Ambient,
    /// The variables its entry names, with their values.
    named: Vec<(String, String)>,
    rho_home: Option<PathBuf>,
}

/// What one call printed and how it ended.
pub struct Ran {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    /// The end of it.
    stderr: Vec<u8>,
}

impl Ready<'_> {
    /// Runs `verb` with `request` and reads its answer with `read`. Logs
    /// the host, the verb, `about` (the pull request or branch), how long it
    /// took and the kind of failure, and nothing the adapter was given or
    /// said.
    pub(crate) async fn ask<T>(
        &self,
        verb: Verb,
        about: &str,
        request: &impl Serialize,
        read: impl FnOnce(&[u8]) -> Result<T, AnswerError>,
    ) -> Result<T, AdapterFailed> {
        let started = Instant::now();
        let answer = match self.run(verb, request).await {
            Ok(ran) => ran.answer(verb, read),
            Err(failed) => Err(failed),
        };
        let host = self.adapter.host();
        let (verb, ms) = (verb.word(), started.elapsed().as_millis());
        match &answer {
            Ok(_) => {
                tracing::debug!(target: "rho_coding_agent::app::pull_requests::adapter::run", host, verb, about, ms, "asked a forge adapter")
            }
            Err(AdapterFailed { kind, .. }) => {
                tracing::warn!(target: "rho_coding_agent::app::pull_requests::adapter::run", host, verb, about, ms, error = %kind, "a forge adapter gave no answer");
            }
        }
        answer
    }

    /// Runs `verb` once, with `request` on its stdin alone.
    pub async fn run(&self, verb: Verb, request: &impl Serialize) -> Result<Ran, AdapterFailed> {
        let input = serde_json::to_vec(request).map_err(|error| {
            AdapterFailed::new(
                FailedAs::NotStarted,
                format!("Couldn't write the request: {error}"),
            )
        })?;
        let mut command = Command::new(&self.program);
        // First: it clears the environment.
        rho_host_process::child_env::apply_base(&mut command, self.rho_home.as_deref(), |name| {
            self.environment.read_os(name)
        });
        command
            .envs(self.named.iter().map(|(name, value)| (name, value)))
            .args(&self.adapter.config.args)
            .arg(verb.word())
            .current_dir(&self.home)
            .kill_on_drop(true);
        let caps = OutputCaps {
            stdout: ANSWER_MAX_BYTES,
            stderr_tail: STDERR_TAIL_BYTES,
        };
        let run = supervised_output_capped(&mut command, input, caps);
        match tokio::time::timeout(CALL_DEADLINE, run).await {
            Ok(Ok(output)) => Ok(Ran {
                status: output.status,
                stdout: output.stdout,
                stderr: output.stderr,
            }),
            Ok(Err(CappedError::Io(error))) => Err(AdapterFailed::new(
                FailedAs::NotStarted,
                format!("Couldn't run {}: {error}", self.program.display()),
            )),
            Ok(Err(CappedError::TooLong)) => Err(AdapterFailed::new(
                FailedAs::BadAnswer,
                format!(
                    "The adapter's {} answer is over {ANSWER_MAX_BYTES} bytes (ANSWER_MAX_BYTES), so rho stopped it.",
                    verb.word()
                ),
            )),
            Err(_) => Err(AdapterFailed::new(
                FailedAs::TimedOut,
                format!(
                    "The adapter's {} didn't answer within {FORGE_DEADLINE_SECS} s (FORGE_DEADLINE_SECS).",
                    verb.word()
                ),
            )),
        }
    }
}

impl Ran {
    /// Its answer, read with `read`, or why there is none.
    fn answer<T>(
        &self,
        verb: Verb,
        read: impl FnOnce(&[u8]) -> Result<T, AnswerError>,
    ) -> Result<T, AdapterFailed> {
        if !self.status.success() {
            return Err(self.failure(verb));
        }
        read(&self.stdout).map_err(|wrong| {
            self.refusal(verb)
                .unwrap_or_else(|| AdapterFailed::bad_answer(verb, wrong))
        })
    }

    /// Why it holds no answer to read, if it doesn't. An error it printed
    /// is one also when it exited 0.
    pub fn refusal(&self, verb: Verb) -> Option<AdapterFailed> {
        if self.status.success() && self.is_json() {
            self.said()
        } else {
            Some(self.failure(verb))
        }
    }

    /// Why the call failed: the error it printed, else the last line of its
    /// stderr, else how it ended.
    fn failure(&self, verb: Verb) -> AdapterFailed {
        if let Some(said) = self.said() {
            return said;
        }
        let failed = |message| AdapterFailed::new(FailedAs::Failed, message);
        let stderr = String::from_utf8_lossy(&self.stderr);
        if let Some(line) = stderr.lines().map(str::trim).rfind(|line| !line.is_empty()) {
            return failed(line.to_owned());
        }
        let verb = verb.word();
        failed(match self.status.code() {
            Some(0) => format!("The adapter's {verb} printed no JSON."),
            Some(code) => {
                format!("The adapter's {verb} exited with status {code} and didn't say why.")
            }
            None => format!("The adapter's {verb} was stopped by a signal."),
        })
    }

    /// The error it printed in the format, if it did.
    fn said(&self) -> Option<AdapterFailed> {
        let error = read_failure(&self.stdout).ok()?.error;
        let kind = match error.kind {
            OrLater::Known(FailureKind::SignedOut) => FailedAs::SignedOut,
            OrLater::Known(FailureKind::NotFound) => FailedAs::NotFound,
            // `Failed`, and a kind a later rho knows.
            OrLater::Known(_) | OrLater::Later(_) => FailedAs::Failed,
        };
        Some(AdapterFailed::new(kind, error.message))
    }

    fn is_json(&self) -> bool {
        serde_json::from_slice::<IgnoredAny>(&self.stdout).is_ok()
    }
}
