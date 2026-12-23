//! A custom host's `auth = { command = [...] }`: a program the user named in
//! their own `config.toml` that prints the host's credential, as git's
//! credential helpers do. `config.toml` is the only file that sets a
//! provider, so no project, plugin or repository can name one.
//!
//! rho runs it as it runs a forge adapter: the program and its arguments,
//! no shell, the base environment and nothing else, from the user's home,
//! with empty input, and stopped after [`DEADLINE`]. The model never runs
//! it, and what it prints is read by `rho_providers` and kept in memory
//! only, never logged.

use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use rho_providers::auth::credential_command::{register_credential_command, CredentialCommand};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::{
    config::ForgeProgram,
    executable::{find_on, is_executable_file},
    process_tree::{supervised_output_capped, CappedError, OutputCaps},
    session_environment::Ambient,
};

/// How long one run may take.
const DEADLINE: Duration = Duration::from_secs(30);

/// The most bytes rho reads of what it prints: a credential is far smaller.
const OUTPUT_MAX_BYTES: usize = 64 << 10;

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
    pub(crate) fn command(&self) -> &[String] {
        &self.command
    }

    /// The command, ready for `rho_providers` to run.
    fn runner(&self) -> CommandRunner {
        CommandRunner {
            config: self.clone(),
        }
    }

    /// Sets it as custom host `provider`'s credential command. An unchanged
    /// one keeps its cached credential.
    pub(crate) fn register(&self, provider: &str) {
        register_credential_command(provider, Arc::new(self.runner()));
    }
}

/// Runs a [`CredentialCommandConfig`] in this process's base environment.
pub(crate) struct CommandRunner {
    config: CredentialCommandConfig,
}

impl CredentialCommand for CommandRunner {
    fn key(&self) -> &[String] {
        self.config.command()
    }

    fn run(&self) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, String>> + Send + '_>> {
        Box::pin(self.run_in(Ambient::ThisProcess))
    }
}

impl CommandRunner {
    /// Runs it once in `environment`'s base set. Errors name the program
    /// and how it ended, never what it printed.
    async fn run_in(&self, environment: Ambient) -> Result<Vec<u8>, String> {
        let home = crate::paths::home_dir_from_env(|name| environment.read_os(name))
            .filter(|home| home.is_absolute())
            .ok_or("no home folder (HOME) is set")?;
        let program = self.program_in(&environment, &home).ok_or_else(|| {
            let named = String::from(self.config.program.clone());
            format!("there's no program {named} that rho may run")
        })?;
        let mut command = Command::new(&program);
        // First: it clears the environment.
        environment.apply_base(&mut command, crate::child_env::rho_home().as_deref());
        command
            .args(&self.config.command[1..])
            .current_dir(&home)
            .kill_on_drop(true);
        let caps = OutputCaps {
            stdout: OUTPUT_MAX_BYTES,
            stderr_tail: 0,
        };
        let run = supervised_output_capped(&mut command, Vec::new(), caps);
        match tokio::time::timeout(DEADLINE, run).await {
            Ok(Ok(output)) if output.status.success() => Ok(output.stdout),
            Ok(Ok(output)) => Err(match output.status.code() {
                Some(code) => format!("{} exited with status {code}", program.display()),
                None => format!("{} was stopped by a signal", program.display()),
            }),
            Ok(Err(CappedError::Io(error))) => {
                Err(format!("couldn't run {}: {error}", program.display()))
            }
            Ok(Err(CappedError::TooLong)) => Err(format!(
                "{} printed over {OUTPUT_MAX_BYTES} bytes (OUTPUT_MAX_BYTES)",
                program.display()
            )),
            Err(_) => Err(format!(
                "{} didn't finish within {} s",
                program.display(),
                DEADLINE.as_secs()
            )),
        }
    }

    fn program_in(&self, environment: &Ambient, home: &std::path::Path) -> Option<PathBuf> {
        match &self.config.program {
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
