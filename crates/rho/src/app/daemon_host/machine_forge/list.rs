//! `rho/forge/list`: each forge of the machine and whether it works. Every
//! forge is asked at once, each until the call's deadline, so one that is
//! slow or broken says so in its own entry.

use std::{collections::BTreeMap, path::PathBuf};

use futures_util::future::join_all;
use rho_protocol::{
    forge_adapter::Status,
    methods::{
        ForgeKind, ForgeListParams, ForgeListResponse, ForgeSource, ForgeState, GhAccount, GhAuth,
        GhFoundBy, GhState, HostPath, ListedForge, FORGE_DEADLINE_SECS, FORGE_LIST,
    },
    Caller, ClientEnvironment, RpcError,
};
use tokio::time::{timeout_at, Instant};

use super::{
    gh_command, host_path, log_call, out_of_time,
    status::{find, state_of, Accounts},
    Machine, Origin, FORGE_DEADLINE,
};
use crate::{
    app::pull_requests::{
        adapter::{
            run::{AdapterFailed, FailedAs},
            ExternalForge, Look,
        },
        holds_sign_in, Runs, Served, GH_ACTIONS, GITHUB,
    },
    config::{ForgeHost, ForgeProgram},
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
        environment: &environment,
        origin,
        deadline,
    };
    let trusted = machine.forges().trusted().await;
    let (listed, signed_in) = tokio::join!(
        join_all(trusted.iter().map(|served| asked.trusted(served))),
        asked.signed_in_besides(&trusted),
    );
    let mut forges = [listed, signed_in].concat();
    forges.sort_by_cached_key(|forge| (forge.host != GITHUB, forge.host.clone()));
    Ok(ForgeListResponse::new(forges))
}

/// What every forge of one call is asked with.
struct Asked<'a> {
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
    /// The forge of a trusted host.
    async fn trusted(&self, served: &Served) -> ListedForge {
        let host = &served.host;
        match &served.runs {
            Runs::Gh(program) => {
                let mut said = self.ask(program.clone(), Accounts::On(host)).await;
                let accounts = std::mem::take(&mut said.accounts);
                listed(host, served.source, &said, accounts)
            }
            Runs::Adapter(adapter) => self.adapter(host, served.source, adapter).await,
        }
    }

    /// The entry of `host`, which `adapter` serves, as it says now.
    async fn adapter(
        &self,
        host: &str,
        source: ForgeSource,
        adapter: &ExternalForge,
    ) -> ListedForge {
        let looked = timeout_at(self.deadline, adapter.look()).await;
        let Look {
            program,
            offers,
            status,
        } = looked.unwrap_or_else(|_| Look {
            program: None,
            offers: None,
            status: Err(AdapterFailed {
                kind: FailedAs::TimedOut,
                message: out_of_time().message,
            }),
        });
        let program = program
            .and_then(|program| host_path(&program).ok())
            .unwrap_or_else(|| HostPath::new(adapter.named().to_string()));
        let account = |login: String, active, refused: Option<String>| {
            let auth = refused.map_or(GhAuth::SignedIn, |why| GhAuth::Refused { why });
            GhAccount::new(host, login, active, auth)
        };
        // It runs, and no sign-in of its works: an account without a login,
        // as `gh` lists one whose token was refused.
        let signed_out = |why| vec![account(String::new(), /*active*/ true, Some(why))];
        let (state, accounts) = match status {
            Ok(None) => (ForgeState::Ready { version: None }, Vec::new()),
            Ok(Some(Status {
                version, accounts, ..
            })) => {
                let accounts = if accounts.is_empty() {
                    signed_out("The adapter says it is signed out.".to_owned())
                } else {
                    let accounts = accounts.into_iter();
                    accounts
                        .map(|said| account(said.login, said.active, said.error))
                        .collect()
                };
                (ForgeState::Ready { version }, accounts)
            }
            Err(AdapterFailed {
                kind: FailedAs::SignedOut,
                message,
            }) => (ForgeState::Ready { version: None }, signed_out(message)),
            Err(AdapterFailed {
                kind: FailedAs::NoProgram,
                ..
            }) => (ForgeState::Missing, Vec::new()),
            Err(AdapterFailed { message, .. }) => (ForgeState::Broken { why: message }, Vec::new()),
        };
        let (label, actions) = offers.map_or_else(
            || ("Forge adapter".to_owned(), Vec::new()),
            |offers| (offers.name.clone(), offers.actions.clone()),
        );
        ListedForge::new(host, label, ForgeKind::Adapter { program }, source, state)
            .with_accounts(accounts)
            .with_actions(actions)
    }

    /// The forges of the hosts but `trusted` that the built-in `gh` holds a
    /// sign-in for. `gh` names them only once it asked each about its
    /// accounts, so none is listed when one hangs past the deadline.
    async fn signed_in_besides(&self, trusted: &[Served]) -> Vec<ListedForge> {
        let mut said = self.ask(ForgeProgram::gh(), Accounts::OfEveryHost).await;
        if let ForgeState::Broken { why } = &said.state {
            tracing::warn!("could not list the hosts gh is signed in to: {why}");
        }
        let mut by_host: BTreeMap<String, Vec<GhAccount>> = BTreeMap::new();
        for account in std::mem::take(&mut said.accounts) {
            let accounts = by_host.entry(account.host.to_ascii_lowercase());
            accounts.or_default().push(account);
        }
        let said = &said;
        let Some((gh, _)) = &said.found else {
            return Vec::new();
        };
        let others = by_host.into_iter().filter(|(host, _)| {
            ForgeHost::try_from(host.clone()).is_ok()
                && !trusted.iter().any(|served| served.host == *host)
        });
        let asked = others.map(|(host, accounts)| async move {
            let held = holds_sign_in(gh_command(gh, self.environment), &host);
            // `gh` also names the host of `GH_HOST`, signed in or not. One it
            // couldn't tell of stays: acting on it doesn't say "no forge".
            match timeout_at(self.deadline, held).await {
                Ok(Ok(false)) => None,
                Ok(Ok(true) | Err(_)) | Err(_) => {
                    Some(listed(&host, ForgeSource::SignedIn, said, accounts))
                }
            }
        });
        join_all(asked).await.into_iter().flatten().collect()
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
fn listed(host: &str, source: ForgeSource, said: &Said, accounts: Vec<GhAccount>) -> ListedForge {
    let label = if host == GITHUB {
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
