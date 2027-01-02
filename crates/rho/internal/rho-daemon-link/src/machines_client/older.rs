//! Linked machines whose rho is too old to connect with this one, and
//! updating it there.
//!
//! Their daemons take no update from this one: a bridge lets a linked
//! machine in as an agent, and a daemon that refused a hello for its version
//! takes an update only from a person's app. So rho there is run over the
//! person's own ssh, as when the machine was linked (`ssh`). The host isn't
//! kept with the link, so it is looked up, and must turn out to be the
//! linked machine before anything changes there.

use std::{ffi::OsStr, path::Path, time::Duration};

use rho_protocol::{Client, DaemonId, DaemonIdentity, LinkState, LinkedMachine};
use serde::Deserialize;

use super::{
    host_key::{setting, settings_of},
    ssh::{SshFailure, SSH_TIMEOUT},
    ssh_hosts::{is_host, ssh_hosts},
    steps::{full_version, list, remote},
    WAIT_POLL,
};
use crate::version::{is_prerelease, version_is_newer};

/// The longest `rho update` runs there.
//
// Tripwire: where rho publishes no program, the update builds it with
// Cargo, which takes a small machine tens of minutes. A connection that
// broke ends long before (`ServerAliveInterval`).
const UPDATE_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// The first rho whose `rho update` takes `--beta` and `--stable`.
const FIRST_RHO_WITH_RELEASES: &str = "3.46.0";

/// A linked machine whose rho is older than this one and can't connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OlderMachine {
    pub id: DaemonId,
    /// What this machine calls it.
    pub name: String,
    /// The version of the rho its daemon runs.
    pub version: String,
    /// The host ssh is asked for.
    pub host: String,
    /// Where ssh then connects, as `user@hostname`.
    pub login: String,
}

/// Why rho on an [`OlderMachine`] was not updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotUpdated {
    Ssh(SshFailure),
    /// `rho update` ran past [`UPDATE_TIMEOUT`].
    TimedOut,
    /// The host is not the linked machine. Nothing was changed there.
    AnotherMachine,
    /// This machine is on the beta, which the rho there can't switch to.
    NoBetaThere,
    /// Nothing newer is out where that rho comes from.
    NothingNewer,
}

/// The linked machines whose rho is older than `this`, this rho's version,
/// and can't connect, once the daemon has tried each one it can dial.
/// `home` holds the person's ssh config.
pub async fn older_machines(
    client: &Client,
    this: &str,
    home: &Path,
) -> anyhow::Result<Vec<OlderMachine>> {
    let machines = loop {
        let machines = list(client).await?.machines;
        // One without an address is waited for, and may never come.
        let dialing = |machine: &LinkedMachine| {
            machine.url.is_some() && machine.state == LinkState::Connecting
        };
        if !machines.iter().any(dialing) {
            break machines;
        }
        tokio::time::sleep(WAIT_POLL).await;
    };
    let hosts = ssh_hosts(home);
    let mut older = Vec::new();
    for machine in machines {
        let LinkState::NeedsUpdate { version } = &machine.state else {
            continue;
        };
        if !version_is_newer(this, version) {
            continue;
        }
        let Some(host) = ssh_host(&machine, &hosts) else {
            continue;
        };
        older.push(OlderMachine {
            login: login(&host).await,
            version: version.clone(),
            id: machine.identity.id,
            name: machine.name,
            host,
        });
    }
    Ok(older)
}

/// The host to reach `machine` at: the one of `hosts`, the person's ssh
/// config, with its name, else where its bridge is.
fn ssh_host(machine: &LinkedMachine, hosts: &[String]) -> Option<String> {
    let named = hosts
        .iter()
        .find(|host| host.eq_ignore_ascii_case(&machine.name));
    if let Some(host) = named {
        return Some(host.clone());
    }
    let url = reqwest::Url::parse(machine.url.as_deref()?).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']);
    is_host(host).then(|| host.to_owned())
}

/// Where ssh connects for `host`, as `user@hostname`; `host` where ssh
/// can't say.
async fn login(host: &str) -> String {
    let Ok(settings) = settings_of(OsStr::new("ssh"), host).await else {
        return host.to_owned();
    };
    match (setting(&settings, "user"), setting(&settings, "hostname")) {
        (Some(user), Some(hostname)) => format!("{user}@{hostname}"),
        _ => host.to_owned(),
    }
}

/// Updates rho on `machine` to the releases `this`, this rho's version, is
/// one of: the beta or Stable. The version that is then installed there. Its
/// daemon moves to it once nothing runs there.
pub async fn update(machine: &OlderMachine, this: &str) -> Result<String, NotUpdated> {
    let args = update_args(&machine.version, this)?;
    let remote = remote(&machine.host);
    let listed = remote
        .run("machines --json", SSH_TIMEOUT, |_| false)
        .await
        .map_err(NotUpdated::Ssh)?;
    let there: Listed = serde_json::from_slice(&listed.stdout)
        .map_err(|_| NotUpdated::Ssh(SshFailure::Unreadable))?;
    if there.this_machine.id != machine.id {
        return Err(NotUpdated::AnotherMachine);
    }
    remote
        .run(args, UPDATE_TIMEOUT, |_| false)
        .await
        .map_err(|failure| match failure {
            SshFailure::TimedOut => NotUpdated::TimedOut,
            failure => NotUpdated::Ssh(failure),
        })?;
    full_version(&remote)
        .await
        .filter(|installed| version_is_newer(installed, &machine.version))
        .ok_or(NotUpdated::NothingNewer)
}

/// What `rho machines --json` prints, as far as it is read here.
#[derive(Deserialize)]
struct Listed {
    this_machine: DaemonIdentity,
}

/// What a rho of version `there` is run with to land on the same side as
/// this one, of version `this`. One from before the choice has only Stable.
fn update_args(there: &str, this: &str) -> Result<&'static str, NotUpdated> {
    let chooses = !version_is_newer(FIRST_RHO_WITH_RELEASES, there);
    match (is_prerelease(this), chooses) {
        (true, true) => Ok("update --beta"),
        (true, false) => Err(NotUpdated::NoBetaThere),
        (false, true) => Ok("update --stable"),
        (false, false) => Ok("update"),
    }
}

#[cfg(test)]
#[path = "older_tests.rs"]
mod tests;
