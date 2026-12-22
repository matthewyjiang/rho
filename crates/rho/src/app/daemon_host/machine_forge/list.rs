//! `rho/forge/list`: each forge of the machine and whether it works. Every
//! forge is asked at once, each until the call's deadline, so one that is
//! slow or broken says so in its own entry.

use std::{collections::BTreeMap, future::ready, path::PathBuf};

use futures_util::future::join_all;
use rho_protocol::{
    methods::{
        ForgeKind, ForgeListParams, ForgeListResponse, ForgeState, GhAccount, GhFoundBy, GhState,
        ListedForge, FORGE_DEADLINE_SECS, FORGE_LIST,
    },
    Caller, ClientEnvironment, RpcError,
};
use tokio::time::{timeout_at, Instant};

use super::{
    host_path, log_call, out_of_time,
    status::{find, state_of, Accounts},
    Machine, Origin, FORGE_DEADLINE,
};
use crate::{
    app::pull_requests::{ForgeRegistry, GH_ACTIONS},
    config::ForgeProgram,
};

/// Answers `rho/forge/list`: github.com, then the hosts with an entry and
/// those the built-in `gh` holds a sign-in for, by host.
pub(super) async fn list(
    machine: &Machine,
    caller: Caller,
    _params: ForgeListParams,
) -> Result<ForgeListResponse, RpcError> {
    log_call(&caller, FORGE_LIST, []);
    let deadline = Instant::now() + FORGE_DEADLINE;
    let login = timeout_at(deadline, machine.login_environment_and_origin());
    let (environment, origin) = login.await.map_err(|_| out_of_time())?;
    let asked = Asked {
        forges: machine.forges(),
        environment: &environment,
        origin,
        deadline,
    };
    let trusted = asked.forges.trusted().await;
    let (listed, signed_in) = tokio::join!(
        join_all(trusted.iter().map(|host| asked.trusted(host))),
        asked.signed_in_besides(&trusted),
    );
    let mut forges: Vec<ListedForge> = listed.into_iter().flatten().chain(signed_in).collect();
    // Stable, so github.com, which comes first, stays there.
    if let Some(others) = forges.get_mut(1..) {
        others.sort_by(|a, b| a.host.cmp(&b.host));
    }
    Ok(ForgeListResponse::new(forges))
}

/// What every forge of one call is asked with.
struct Asked<'a> {
    forges: &'a ForgeRegistry,
    environment: &'a ClientEnvironment,
    origin: Origin,
    deadline: Instant,
}

/// What a `gh` said of itself.
struct Said {
    /// The program, when one was found.
    found: Option<(PathBuf, GhFoundBy)>,
    state: ForgeState,
    accounts: Vec<GhAccount>,
}

impl Asked<'_> {
    /// The forge of `host`, a trusted one; `None` when its entry went
    /// meanwhile.
    async fn trusted(&self, host: &str) -> Option<ListedForge> {
        let served = self.forges.serving(host, || ready(false)).await?;
        let said = self.ask(served.program, Accounts::On(host)).await;
        Some(listed(host, served.source, &said, said.accounts.clone()))
    }

    /// The forges of the hosts but `trusted` that the built-in `gh` holds a
    /// sign-in for. `gh` names them only once it asked each about its
    /// accounts, so none is listed when one hangs past the deadline.
    async fn signed_in_besides(&self, trusted: &[String]) -> Vec<ListedForge> {
        let mut said = self.ask(ForgeProgram::gh(), Accounts::OfEveryHost).await;
        if let ForgeState::Broken { why } = &said.state {
            tracing::warn!("could not list the hosts gh is signed in to: {why}");
        }
        let mut by_host: BTreeMap<String, Vec<GhAccount>> = BTreeMap::new();
        for account in std::mem::take(&mut said.accounts) {
            let accounts = by_host.entry(account.host.to_ascii_lowercase());
            accounts.or_default().push(account);
        }
        let mut forges = Vec::new();
        for (host, accounts) in by_host {
            if trusted.contains(&host) {
                continue;
            }
            // An account is a sign-in `gh` holds, working or not.
            if let Some(served) = self.forges.serving(&host, || ready(true)).await {
                forges.push(listed(&host, served.source, &said, accounts));
            }
        }
        forges
    }

    /// Asks `program`, a `gh`, for its state and the accounts it has.
    async fn ask(&self, program: ForgeProgram, of: Accounts<'_>) -> Said {
        let said = |found, state| Said {
            found,
            state,
            accounts: Vec::new(),
        };
        let broken = |why| ForgeState::Broken { why };
        let late = || broken(out_of_time().message);
        let looked = find(program, self.environment, self.origin);
        let found = match timeout_at(self.deadline, looked).await {
            Ok(Ok(Some(found))) => found,
            Ok(Ok(None)) => return said(None, ForgeState::Missing),
            Ok(Err(error)) => return said(None, broken(error.message)),
            Err(_) => return said(None, late()),
        };
        let asked = state_of(found.0.clone(), self.environment, of);
        let state = match timeout_at(self.deadline, asked).await {
            Ok(Ok(GhState::Ready { version, accounts })) => {
                return Said {
                    found: Some(found),
                    state: ForgeState::Ready {
                        version: Some(version),
                    },
                    accounts,
                }
            }
            Ok(Ok(GhState::Broken { why })) => broken(why),
            Ok(Ok(_)) => ForgeState::Unknown,
            Ok(Err(error)) => broken(error.message),
            Err(_) => {
                tracing::warn!(
                    deadline_secs = FORGE_DEADLINE_SECS,
                    "a gh didn't say how it is in time, so it was killed"
                );
                late()
            }
        };
        said(Some(found), state)
    }
}

/// The entry of `host`, whose `gh` said `said`.
fn listed(
    host: &str,
    source: rho_protocol::methods::ForgeSource,
    said: &Said,
    accounts: Vec<GhAccount>,
) -> ListedForge {
    let label = if host == "github.com" {
        "GitHub"
    } else {
        "GitHub Enterprise"
    };
    // A path that isn't UTF-8 can't travel, so it is left out.
    let found = said.found.as_ref();
    let kind = ForgeKind::Gh {
        program: found.and_then(|(gh, _)| host_path(gh).ok()),
        found_by: found.map(|(_, found_by)| *found_by),
    };
    ListedForge::new(host, label, kind, source, said.state.clone())
        .with_accounts(accounts)
        .with_actions(GH_ACTIONS.to_vec())
}
