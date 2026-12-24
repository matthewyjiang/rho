//! A custom host's `auth = { command = [...] }`: a program the user named in
//! their own `config.toml` that prints the host's credential, as git's
//! credential helpers do. `config.toml` is the only file that sets a
//! provider, so no project, plugin or repository can name one.
//!
//! rho runs it as it runs a forge adapter ([`ProgramRunner`]): the program
//! and its arguments, no shell, the base environment of the user's login
//! shell and nothing else, from the user's home, with empty input, in a
//! process group of its own that is killed after [`CREDENTIAL_LIMITS`]'s
//! deadline. rho never offers the command to the model as a tool, and what
//! it prints is read by `rho_providers` and kept in memory only, never
//! logged.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Output,
    sync::Arc,
    time::Duration,
};

use futures_util::future::BoxFuture;
use rho_protocol::ClientEnvironment;
use rho_providers::{
    auth::credential_command::{register_credential_command, CredentialCommand},
    provider::CustomHostAuth,
};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::{
    app::user_login::{Origin, UserLogin},
    client_variables::ClientVariables,
    config::{ConfigError, ForgeProgram, ProviderEndpointConfig},
    executable::{find_on, is_executable_file},
    process_tree::{supervised_output_streamed, CappedError, OutputCaps},
    session_environment::Ambient,
};

/// How long a program may run and how much of what it prints rho reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RunLimits {
    /// Past this, the program and everything it started are killed.
    pub(crate) deadline: Duration,
    /// One byte more of standard output kills it too.
    pub(crate) output_max_bytes: usize,
}

/// A credential command's limits: a credential is far smaller than 64 KiB.
pub(crate) const CREDENTIAL_LIMITS: RunLimits = RunLimits {
    deadline: Duration::from_secs(30),
    output_max_bytes: 64 << 10,
};

/// Why [`run_within`] has no output.
#[derive(Debug)]
pub(crate) enum RunFailure {
    Io(std::io::Error),
    TooLong,
    TimedOut,
}

/// Runs `command` with empty input, in a process group of its own (a job on
/// Windows) that is killed whole when it passes `limits` or the caller stops
/// waiting. Keeps the last `stderr_tail` bytes of its error output, and
/// hands `on_printed` its standard output as it comes.
pub(crate) async fn run_within(
    mut command: Command,
    limits: RunLimits,
    stderr_tail: usize,
    on_printed: impl FnMut(&[u8]),
) -> Result<Output, RunFailure> {
    command.kill_on_drop(true);
    let caps = OutputCaps {
        stdout: limits.output_max_bytes,
        stderr_tail,
    };
    let run = supervised_output_streamed(&mut command, Vec::new(), caps, on_printed);
    match tokio::time::timeout(limits.deadline, run).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(CappedError::Io(error))) => Err(RunFailure::Io(error)),
        Ok(Err(CappedError::TooLong)) => Err(RunFailure::TooLong),
        Err(_) => Err(RunFailure::TimedOut),
    }
}

/// `auth = { command = [...] }` as read. Only `config.toml` holds
/// providers, so only the user names this program.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AuthTable {
    command: Vec<String>,
}

impl AuthTable {
    /// Checks the program it names.
    pub(crate) fn parse(self) -> Result<CredentialCommandConfig, String> {
        CredentialCommandConfig::new(self.command)
    }

    /// Reads `providers.custom.<provider>.auth`, naming that key when it is wrong.
    pub(crate) fn parse_for(
        provider: &str,
        table: Option<Self>,
    ) -> Result<Option<CredentialCommandConfig>, ConfigError> {
        table
            .map(Self::parse)
            .transpose()
            .map_err(|error| ConfigError::at(format!("providers.custom.{provider}.auth"), error))
    }
}

/// `auth = { command = ["program", "arg", …] }`, written back as it was read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct CredentialCommandConfig {
    /// The list as configured, which also identifies the command across
    /// config reloads.
    command: Vec<String>,
    #[serde(skip)]
    program: ForgeProgram,
}

impl CredentialCommandConfig {
    /// `command`, the program and its arguments.
    pub(crate) fn new(command: Vec<String>) -> Result<Self, String> {
        let program = command
            .first()
            .cloned()
            .ok_or("`command` names no program; give it as the first of the list")?;
        let program = ForgeProgram::try_from(program).map_err(|_| {
            "the command's program is an absolute path, one from the home (\"~/bin/token\"), or a name on the PATH"
                .to_owned()
        })?;
        Ok(Self { command, program })
    }

    /// The program and its arguments, as configured.
    #[cfg(test)]
    pub(crate) fn command(&self) -> &[String] {
        &self.command
    }

    /// The command, ready to run with `login`'s environment.
    fn runner(&self, login: Arc<UserLogin>) -> ProgramRunner {
        ProgramRunner {
            command: self.command.clone(),
            program: self.program.clone(),
            login,
            limits: CREDENTIAL_LIMITS,
        }
    }
}

/// The auth modes a custom host with `auth` offers: only its command, when
/// it has one.
pub(crate) fn host_auth(auth: Option<&CredentialCommandConfig>) -> CustomHostAuth {
    match auth {
        Some(_) => CustomHostAuth::Command,
        None => CustomHostAuth::Optional,
    }
}

/// Hands each custom host's credential command to the providers that run
/// it. One whose command and `base_url` didn't change keeps its cached
/// credential.
pub(crate) fn register_all(hosts: &BTreeMap<String, ProviderEndpointConfig>) {
    for (provider, endpoint) in hosts {
        if let Some(auth) = &endpoint.auth {
            let runner = auth.runner(UserLogin::of_this_process());
            register_credential_command(provider, endpoint.base_url.as_str(), Arc::new(runner));
        }
    }
}

/// Runs a program the user named for something it prints, such as a
/// credential, as a forge adapter runs: found and run with the environment
/// of the user's login shell (`login`), so a daemon started with a shorter
/// `PATH` finds what the user's terminal does.
pub(crate) struct ProgramRunner {
    /// The program as configured, then its arguments.
    command: Vec<String>,
    program: ForgeProgram,
    login: Arc<UserLogin>,
    limits: RunLimits,
}

impl CredentialCommand for ProgramRunner {
    fn key(&self) -> &[String] {
        &self.command
    }

    fn run(&self) -> BoxFuture<'_, Result<Vec<u8>, String>> {
        Box::pin(self.run_once())
    }
}

impl ProgramRunner {
    /// Runs it once and hands back its standard output. Errors name the
    /// program and how it ended, never what it printed on either stream.
    pub(crate) async fn run_once(&self) -> Result<Vec<u8>, String> {
        let (environment, home, program) = self.find().await?;
        let mut command = Command::new(&program);
        // First: it clears the environment.
        environment.apply_base(&mut command, crate::child_env::rho_home().as_deref());
        command.args(&self.command[1..]).current_dir(&home);
        let shown = program.display();
        match run_within(command, self.limits, /*stderr_tail*/ 0, |_| ()).await {
            Ok(output) if output.status.success() => Ok(output.stdout),
            Ok(output) => Err(match output.status.code() {
                Some(code) => format!("{shown} exited with status {code}"),
                None => format!("{shown} was stopped by a signal"),
            }),
            Err(RunFailure::Io(error)) => Err(format!("couldn't run {shown}: {error}")),
            Err(RunFailure::TooLong) => Err(format!(
                "{shown} printed over {} bytes",
                self.limits.output_max_bytes
            )),
            Err(RunFailure::TimedOut) => Err(format!(
                "{shown} didn't finish within {} s",
                self.limits.deadline.as_secs()
            )),
        }
    }

    /// The login environment, the home in it and the program found there.
    /// When the environment kept from an earlier run lacks the program, the
    /// login shell is asked anew, as the user may have just installed it.
    async fn find(&self) -> Result<(Ambient, PathBuf, PathBuf), String> {
        let (environment, origin) = self.login.environment_and_origin().await;
        let found = self.find_in(&environment);
        if found.is_ok() || origin != Origin::LoginShell {
            return found;
        }
        let finds = |environment: &ClientEnvironment| self.find_in(environment).is_ok();
        let (environment, _) = self.login.environment_finding(finds).await;
        self.find_in(&environment)
    }

    fn find_in(
        &self,
        environment: &ClientEnvironment,
    ) -> Result<(Ambient, PathBuf, PathBuf), String> {
        let variables: ClientVariables = environment
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let environment = Ambient::Client(Arc::new(variables));
        let home = crate::paths::home_dir_from_env(|name| environment.read_os(name))
            .filter(|home| home.is_absolute())
            .ok_or("your login environment names no home folder (HOME)")?;
        let program = self
            .program_in(&environment, &home)
            .ok_or_else(|| match &self.program {
                ForgeProgram::Named(name) => {
                    format!("{name} isn't on the PATH your login shell sets")
                }
                named => format!("there's no program {named} that rho may run"),
            })?;
        Ok((environment, home, program))
    }

    fn program_in(&self, environment: &Ambient, home: &Path) -> Option<PathBuf> {
        match &self.program {
            ForgeProgram::At(path) => Some(path.clone()).filter(|path| is_executable_file(path)),
            ForgeProgram::InHome(rest) => {
                Some(home.join(rest)).filter(|path| is_executable_file(path))
            }
            ForgeProgram::Named(name) => find_on(name, environment.path().as_deref()),
        }
    }
}

#[cfg(test)]
#[path = "credential_command_tests.rs"]
mod tests;
