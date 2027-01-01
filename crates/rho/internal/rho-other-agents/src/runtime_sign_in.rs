//! Whether the agent of an external runtime that keeps its own sign-in is
//! signed in, as a person's client asks (`rho/runtime/sign_in_status`) and
//! as a failed run finds out why it failed, and what a person runs to sign
//! in.
//!
//! How each agent is asked, and what asking may do to its stored sign-in,
//! is its runtime's ([`crate::claude_runtime::auth`],
//! [`crate::antigravity_runtime::auth`], [`crate::kiro_runtime::auth`]). Devin's sign-in is checked on its
//! own ([`crate::devin_runtime::auth`]).

use std::path::Path;

use crate::{
    agent_runtime::AgentRuntime, ambient::Ambient, antigravity_runtime, claude_runtime,
    cli_runtime::CliExecutable, kiro_runtime,
};

/// An agent that keeps its own sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    ClaudeCode,
    Antigravity,
    Kiro,
}

/// What an agent says of its sign-in without a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInState {
    SignedIn,
    /// Stored, but past the date it was said to last.
    Expired,
    /// The agent said so.
    SignedOut,
    /// It could not be asked, or did not answer.
    Unknown,
}

impl SignIn {
    /// The sign-in a session on `runtime` uses, for those a client can ask
    /// about and start. Kiro's is not: a person signs in with `kiro-cli`.
    pub fn of(runtime: AgentRuntime) -> Option<Self> {
        match runtime {
            AgentRuntime::ClaudeCli => Some(Self::ClaudeCode),
            AgentRuntime::Antigravity => Some(Self::Antigravity),
            AgentRuntime::Rho | AgentRuntime::Devin | AgentRuntime::Kiro => None,
        }
    }

    /// The runtime whose agent keeps it.
    pub fn runtime(self) -> AgentRuntime {
        match self {
            Self::ClaudeCode => AgentRuntime::ClaudeCli,
            Self::Antigravity => AgentRuntime::Antigravity,
            Self::Kiro => AgentRuntime::Kiro,
        }
    }

    /// The program a session from `environment` runs; `None` when it is
    /// missing.
    pub fn program(self, environment: &Ambient) -> Option<CliExecutable> {
        match self {
            Self::ClaudeCode => claude_runtime::executable::resolve(environment).ok(),
            Self::Antigravity => antigravity_runtime::executable::resolve(environment).ok(),
            Self::Kiro => kiro_runtime::executable::resolve(environment).ok(),
        }
    }

    /// Asks `program`, run in `environment`. Claude Code's stored sign-in
    /// stays as it is. Antigravity may renew its own, so it is asked only
    /// for a person who chose it.
    pub async fn state(self, program: &CliExecutable, environment: &Ambient) -> SignInState {
        self.status(program, environment).await.0
    }

    /// The state and, only for a verified login, the account a person can sign out.
    pub async fn status(
        self,
        program: &CliExecutable,
        environment: &Ambient,
    ) -> (SignInState, Option<String>) {
        match self {
            Self::ClaudeCode => claude_runtime::auth::sign_in_status(program, environment).await,
            Self::Antigravity => (
                antigravity_runtime::auth::sign_in_state(program, environment).await,
                None,
            ),
            Self::Kiro => (
                kiro_runtime::auth::sign_in_state(program, environment).await,
                None,
            ),
        }
    }

    /// Whether nobody is signed in, asked by Rho on its own, as after a run
    /// that failed without saying why. Claude Code can report an ended
    /// sign-in as another problem, and `kiro-cli` can end before it answers,
    /// so they are asked. Antigravity asks for a sign-in itself, and asking
    /// it could renew the stored one, so it is not, and nothing is known of
    /// it.
    pub async fn is_known_missing(self, program: &CliExecutable, environment: &Ambient) -> bool {
        match self {
            Self::ClaudeCode | Self::Kiro => {
                self.state(program, environment).await == SignInState::SignedOut
            }
            Self::Antigravity => false,
        }
    }

    /// Whether a session in `workspace` may use credentials of the project's
    /// instead, so that a missing sign-in would not explain its failure.
    pub(crate) fn project_may_replace_it(self, workspace: &Path, environment: &Ambient) -> bool {
        match self {
            Self::ClaudeCode => claude_runtime::auth::project_may_sign_in(workspace, environment),
            Self::Antigravity | Self::Kiro => false,
        }
    }

    /// The arguments its program signs a person in with.
    pub fn login_args(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => claude_runtime::auth::login_args(),
            Self::Antigravity => antigravity_runtime::executable::LOGIN_ARGS,
            Self::Kiro => kiro_runtime::auth::LOGIN_ARGS,
        }
    }

    /// What a person runs in a terminal to sign in with `program`: by name,
    /// or by its path for Rho's own copy, which no `PATH` finds.
    pub fn command(self, program: &CliExecutable) -> String {
        let name = match self {
            Self::ClaudeCode => claude_runtime::executable::ADAPTER_PROGRAM,
            Self::Antigravity => antigravity_runtime::executable::AGY_PROGRAM,
            Self::Kiro => kiro_runtime::executable::KIRO_PROGRAM,
        };
        let own_copy = claude_runtime::executable::own_copy();
        let program = match own_copy.as_deref() == Some(program.path()) {
            true => shell_quoted(program.path()),
            false => name.to_owned(),
        };
        format!("{program} {}", self.login_args().join(" "))
    }

    /// What a run that failed because nobody is signed in reports, for
    /// people in any client.
    pub(crate) fn signed_out(self, environment: &Ambient) -> String {
        let agent = self.runtime().display_name();
        match self.program(environment) {
            Some(program) => format!(
                "{agent} is signed out. To sign in, run `{}` in a terminal on the machine this agent runs on, then try again.",
                self.command(&program)
            ),
            None => format!("{agent} is signed out. Sign in to it, then try again."),
        }
    }
}

/// `path` as one word of a command line: for a POSIX shell, or on Windows
/// for `cmd.exe`, the shell Rho opens there.
fn shell_quoted(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        let plain = |character: char| {
            character.is_alphanumeric() || matches!(character, '\\' | '/' | ':' | '.' | '_' | '-')
        };
        return match path.chars().all(plain) {
            true => path.into_owned(),
            false => format!("\"{path}\""),
        };
    }
    shell_words::quote(&path).into_owned()
}
