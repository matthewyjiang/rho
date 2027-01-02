//! Finding `gh` as a person set it or as a terminal would, and saying
//! whether it runs and which accounts it is signed in to. It is found in
//! `GhCli::find`'s order, which the daemon's pull request reads share.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use rho_protocol::{
    methods::{ForgeState, GhAccount, GhAuth, GhFoundBy, GhTokenSource, HostPath},
    ClientEnvironment, ErrorCode, RpcError,
};
use serde::Deserialize;

use super::{gh_command, var};
use crate::{forges::ForgeProgram, login_shell_finds, GhCli, Sought};
use rho_host_process::supervised_command::supervised_output;
use rho_host_process::user_login::{Origin, LOGIN_SHELL_DEADLINE};

/// What a `gh` too old for `gh auth status --json` is said to be.
pub const TOO_OLD: &str = "This gh can't list its accounts as JSON (gh auth status --json). Update it to a newer release.";

/// `program`, a `gh`, where the user set it or, for a name, where a
/// terminal finds it, in `GhCli::find`'s order: on the login's `PATH`, then through the login shell, then among mise's shims.
/// The login shell is asked only when the environment isn't what it
/// printed, whose `PATH` is the shell's own, and then with that
/// environment, within [`LOGIN_SHELL_DEADLINE`].
pub async fn find(
    program: ForgeProgram,
    environment: &ClientEnvironment,
    origin: Origin,
) -> Result<Option<(PathBuf, GhFoundBy)>, RpcError> {
    let cli = GhCli::new(program, |name| var(environment, name).map(OsString::from));
    let name = match cli.sought() {
        Sought::Set(set) => return Ok(set.map(|gh| (gh, GhFoundBy::Setting))),
        Sought::Named(name) => name,
    };
    if let Some(gh) = cli.on_path(name) {
        return Ok(Some((gh, GhFoundBy::Path)));
    }
    let shell = var(environment, "SHELL").filter(|shell| !shell.is_empty());
    // A shell that printed the environment named its `PATH` already, and
    // one that hung would hang again.
    if let (Origin::Fallback, Some(shell)) = (origin, shell) {
        let asked = login_shell_finds(OsStr::new(shell), name, Some(environment));
        match tokio::time::timeout(LOGIN_SHELL_DEADLINE, asked).await {
            Ok(Some(gh)) => return Ok(Some((gh, GhFoundBy::LoginShell))),
            Ok(None) => {}
            Err(_) => {
                return Err(RpcError::new(ErrorCode::HostCallFailed, format!(
                    "The login shell, {shell}, didn't say where {name} is within {} s (LOGIN_SHELL_DEADLINE).",
                    LOGIN_SHELL_DEADLINE.as_secs()
                )))
            }
        }
    }
    Ok(cli.among_mise(name).map(|gh| (gh, GhFoundBy::Mise)))
}

/// Whose accounts [`state_of`] lists. `gh` asks each host about its
/// accounts, so one that hangs holds up a list that names it.
#[derive(Clone, Copy)]
pub enum Accounts<'a> {
    OfEveryHost,
    On(&'a str),
}

/// Whether `gh` runs, as `gh --version` says, and the accounts
/// `gh auth status --json hosts` lists. A `gh` that fails to list them is
/// broken; one that lists a failing account still lists it, whatever it
/// exits with. The accounts are empty unless it is [`ForgeState::Ready`].
pub async fn state_of(
    gh: &Path,
    environment: &ClientEnvironment,
    of: Accounts<'_>,
) -> (ForgeState, Vec<GhAccount>) {
    let broken = |why: String| (ForgeState::Broken { why }, Vec::new());
    let mut command = gh_command(gh, environment);
    command.arg("--version");
    let version = match supervised_output(&mut command).await {
        Err(error) => return broken(format!("Couldn't run it: {error}")),
        Ok(output) if !output.status.success() => {
            let said = [output.stdout, output.stderr].concat();
            let said = String::from_utf8_lossy(&said);
            return broken(match said.trim() {
                "" => format!("It exited with {}.", output.status),
                said => said.to_owned(),
            });
        }
        Ok(output) => version_number(&String::from_utf8_lossy(&output.stdout)),
    };
    let mut command = gh_command(gh, environment);
    command.args(["auth", "status", "--json", "hosts"]);
    if let Accounts::On(host) = of {
        command.arg(format!("--hostname={host}"));
    }
    let listed = match supervised_output(&mut command).await {
        Err(error) => return broken(format!("Couldn't run it: {error}")),
        Ok(output) => output.stdout,
    };
    let Some(accounts) = accounts(&listed) else {
        return broken(TOO_OLD.to_owned());
    };
    let version = Some(version);
    (ForgeState::Ready { version }, accounts)
}

/// `2.99.0` from `gh version 2.99.0 (2026-09-01)`, or the first line as it
/// is when it reads otherwise.
fn version_number(version: &str) -> String {
    let first = version.lines().next().unwrap_or_default();
    first
        .strip_prefix("gh version ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or(first)
        .to_owned()
}

/// `gh auth status --json hosts`: each host's accounts.
#[derive(Deserialize)]
struct AuthStatus {
    hosts: BTreeMap<String, Vec<AuthAccount>>,
}

/// One account as `gh auth status` lists it. `state` is `success` once
/// the forge took its token; otherwise `error` says why.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthAccount {
    state: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    active: bool,
    host: String,
    #[serde(default)]
    login: String,
    #[serde(default)]
    token_source: Option<String>,
    #[serde(default)]
    scopes: Option<String>,
    #[serde(default)]
    git_protocol: Option<String>,
}

/// The accounts `listed`, what `gh auth status --json hosts` printed,
/// names, by host; `None` when it isn't that JSON, as from a `gh` too old
/// to print it.
fn accounts(listed: &[u8]) -> Option<Vec<GhAccount>> {
    let status: AuthStatus = serde_json::from_slice(listed).ok()?;
    Some(status.hosts.into_values().flatten().map(account).collect())
}

/// `listed` as the wire carries it. A token the forge refused reaches `gh`
/// as a raw 401, which says nothing a person needs; any other failure is
/// `gh` not reaching the forge, said in its first line.
fn account(listed: AuthAccount) -> GhAccount {
    let auth = if listed.state == "success" {
        GhAuth::SignedIn
    } else {
        let why = listed.error.unwrap_or(listed.state);
        if why.contains("401") || why.contains("Bad credentials") {
            GhAuth::Refused {
                why: "GitHub refused its token.".to_owned(),
            }
        } else {
            let line = why.lines().next().unwrap_or_default().trim();
            GhAuth::Unreachable {
                why: line.to_owned(),
            }
        }
    };
    GhAccount::new(listed.host, listed.login, listed.active, auth).with_details(
        listed.git_protocol,
        listed.token_source.as_deref().and_then(token_source),
        listed.scopes.filter(|scopes| !scopes.is_empty()),
    )
}

/// Where `gh` says a token comes from: `keyring`, the name of a variable
/// such as `GH_TOKEN`, or the path of a file, as its `hosts.yml`.
fn token_source(source: &str) -> Option<GhTokenSource> {
    let variable = source
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    match source {
        "" => None,
        "keyring" => Some(GhTokenSource::Keyring),
        _ if variable => Some(GhTokenSource::Variable {
            name: source.to_owned(),
        }),
        _ => Some(GhTokenSource::File {
            path: HostPath::new(source),
        }),
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
