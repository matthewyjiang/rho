//! One question to what connects a host ([`Source`]), and why it may get no
//! answer.

use std::{
    fmt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use rho_protocol::{forge_adapter::AnswerError, methods::FORGE_DEADLINE_SECS, ClientEnvironment};
use serde::Serialize;

use super::{host::HostScript, program};
use crate::forges::{AdapterConfig, ForgeProgram};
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

/// What a call asks: the function of a script, and the last argument of an
/// adapter program's command.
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

/// Why a call gave no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct CallFailed {
    pub kind: FailedAs,
    /// For people. It may be the adapter's own words, so it is never logged.
    pub message: String,
}

/// What kind of [`CallFailed`] it is, which logs name.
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

impl CallFailed {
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

    pub(super) fn timed_out(verb: Verb) -> Self {
        Self::new(
            FailedAs::TimedOut,
            format!(
                "The adapter's {} didn't answer within {FORGE_DEADLINE_SECS} s (FORGE_DEADLINE_SECS).",
                verb.word()
            ),
        )
    }
}

/// What connects a host, run with what the user's login gives.
pub struct Source {
    host: String,
    by: By,
    login: Arc<UserLogin>,
}

enum By {
    Script(Arc<HostScript>),
    /// An adapter program of `[forges]`, which Rho 4.0 drops with
    /// [`program`].
    Program(AdapterConfig),
}

impl Source {
    pub fn script(script: Arc<HostScript>, login: Arc<UserLogin>) -> Self {
        Self {
            host: script.host.clone(),
            by: By::Script(script),
            login,
        }
    }

    pub fn program(host: String, config: AdapterConfig, login: Arc<UserLogin>) -> Self {
        Self {
            host,
            by: By::Program(config),
            login,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The script, unless a program connects the host.
    pub(super) fn as_script(&self) -> Option<&HostScript> {
        match &self.by {
            By::Script(script) => Some(script),
            By::Program(_) => None,
        }
    }

    /// The program it can't do without, as it names it.
    pub fn named(&self) -> &ForgeProgram {
        match &self.by {
            By::Script(script) => &script.program,
            By::Program(config) => &config.program,
        }
    }

    /// Finds the program and its variables in the login environment. When
    /// that lacks one, the login shell is asked anew, as the user may have
    /// just installed or set it. A shell that hung isn't.
    pub async fn ready(&self) -> Result<Ready<'_>, CallFailed> {
        let (environment, origin) = self.login.environment_and_origin().await;
        let ready = self.ready_in(&environment);
        if ready.is_ok() || origin != Origin::LoginShell {
            return ready.map_err(|failed| self.for_want_of_a_shell(failed, origin));
        }
        let finds = |environment: &ClientEnvironment| self.ready_in(environment).is_ok();
        let (environment, origin) = self.login.environment_finding(finds).await;
        self.ready_with(&environment, origin)
    }

    /// `failed`, unless the login shell failed and what rho misses is
    /// something that shell finds: that says nothing about the adapter, so
    /// it is no definite answer, as one that ends a watch is.
    fn for_want_of_a_shell(&self, failed: CallFailed, origin: Origin) -> CallFailed {
        let by_path =
            failed.kind == FailedAs::NoProgram && !matches!(self.named(), ForgeProgram::Named(_));
        if by_path || origin == Origin::LoginShell || self.login.account().is_none() {
            return failed;
        }
        let why = format!(
            "{} Your login shell gave rho no environment, so rho looked without it. Check the files that shell reads. If this stays, restart the daemon.",
            failed.message
        );
        CallFailed::new(FailedAs::NotStarted, why)
    }

    /// [`Self::ready`] in an environment the login shell just gave, without
    /// asking it again when the program isn't there.
    pub(super) fn ready_with(
        &self,
        environment: &ClientEnvironment,
        origin: Origin,
    ) -> Result<Ready<'_>, CallFailed> {
        self.ready_in(environment)
            .map_err(|failed| self.for_want_of_a_shell(failed, origin))
    }

    fn ready_in(&self, environment: &ClientEnvironment) -> Result<Ready<'_>, CallFailed> {
        let variables: ClientVariables = environment
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let environment = Ambient::Client(Arc::new(variables));
        let home = rho_other_agents::paths::home_dir_from_env(|name| environment.read_os(name))
            .filter(|home| home.is_absolute())
            .ok_or_else(|| {
                let why = "Your login environment names no home folder (HOME).";
                CallFailed::new(FailedAs::NoVariable, why)
            });
        let program = match self.named() {
            ForgeProgram::At(path) => Some(path.clone()).filter(|path| is_executable_file(path)),
            ForgeProgram::InHome(rest) => {
                Some(home.clone()?.join(rest)).filter(|path| is_executable_file(path))
            }
            ForgeProgram::Named(name) => find_on(name, environment.path().as_deref()),
        };
        let program = program.ok_or_else(|| {
            let named = self.named();
            let why = match named {
                ForgeProgram::Named(_) => {
                    format!("{named} isn't on the PATH your login shell sets.")
                }
                ForgeProgram::At(_) | ForgeProgram::InHome(_) => {
                    format!("There's no program at {named} that rho may run.")
                }
            };
            CallFailed::new(FailedAs::NoProgram, why)
        })?;
        match &self.by {
            By::Script(script) => script.variables(&environment).map(drop)?,
            By::Program(config) => program::variables(config, &environment).map(drop)?,
        }
        Ok(Ready {
            source: self,
            program,
            home: home?,
            environment,
        })
    }
}

/// A source whose program was found: it can be asked.
pub struct Ready<'a> {
    source: &'a Source,
    pub program: PathBuf,
    /// The user's home, which programs run in.
    pub(super) home: PathBuf,
    pub(super) environment: Ambient,
}

impl Ready<'_> {
    /// Asks `verb` with `request` and reads its answer with `read`. Logs
    /// the host, the verb, `about` (the pull request or branch), how long it
    /// took and the kind of failure, and nothing it was given or
    /// said.
    pub(crate) async fn ask<T>(
        &self,
        verb: Verb,
        about: &str,
        request: &impl Serialize,
        read: impl FnOnce(&[u8]) -> Result<T, AnswerError>,
    ) -> Result<T, CallFailed> {
        let started = Instant::now();
        let answer = self
            .answer(verb, request)
            .await
            .and_then(|answer| read(&answer).map_err(|wrong| CallFailed::bad_answer(verb, wrong)));
        let host = self.source.host();
        let (verb, ms) = (verb.word(), started.elapsed().as_millis());
        match &answer {
            Ok(_) => {
                tracing::debug!(target: "rho_coding_agent::app::pull_requests::adapter::run", host, verb, about, ms, "asked a forge adapter")
            }
            Err(CallFailed { kind, .. }) => {
                tracing::warn!(target: "rho_coding_agent::app::pull_requests::adapter::run", host, verb, about, ms, error = %kind, "a forge adapter gave no answer");
            }
        }
        answer
    }

    /// The JSON text that answers `verb`.
    pub async fn answer(
        &self,
        verb: Verb,
        request: &impl Serialize,
    ) -> Result<Vec<u8>, CallFailed> {
        match &self.source.by {
            By::Script(script) => script.answer(self, verb, request).await,
            By::Program(config) => program::answer(self, config, verb, request).await,
        }
    }
}
