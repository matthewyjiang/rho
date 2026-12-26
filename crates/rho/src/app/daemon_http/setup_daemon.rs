//! `rho daemon bridge setup`, `pair` and `remove` where no earlier setup gave
//! the bridge a service of its own: the daemon listens itself, as its listen
//! record says (`app::daemon_listen`), and rho's own service keeps it running.
//! The flags and the pairing string are what they were.

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Context as _;
use rho_protocol::{
    methods::{DaemonNetworkApply, DaemonServiceOn},
    Client, ClientError, DaemonNetworkApplyParams, DaemonServiceOnParams, ErrorCode, NetworkStatus,
};
use rho_providers::credentials::CredentialStoreBackend;

use super::{
    bridge_store, firewall,
    reached::{self, Reached},
    self_check::{self, Check, Serving},
    server::ws_url,
    setup::{self, address_gone, issue_pairing, keyring_warning, listen_port, plan, Listen, Plan},
};
use crate::{
    app::{
        config_repository::ConfigRepository,
        daemon_cli::{self, Reach},
        daemon_listen::{
            changes::{self, opened, DroppedBridge, Undo, NOT_CHANGED},
            record::{self, ListenRecord},
        },
        daemon_service_cli::listens_here,
    },
    cli::{BridgeSetupArgs, Cli},
    credential_store,
    daemon::{
        self,
        own_service::{OwnService, ServiceState},
        replaced_services::Held,
        ConnectAs, ConnectError, DaemonPaths, ServiceManager,
    },
    daemon_service,
};

/// `rho daemon bridge setup`, which `held` keeps older services from moving
/// for.
pub(super) async fn setup(
    args: &BridgeSetupArgs,
    cli: &Cli,
    held: Option<Held>,
) -> anyhow::Result<()> {
    let plan = plan(Listen::of(args, listen_port)?, &args.allow_host).await?;
    let own = ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    if cfg!(target_os = "linux") {
        if let Some(warning) = keyring_warning(ServiceManager::Systemd)? {
            eprintln!("{warning}");
        }
    }
    let paths = DaemonPaths::of_this_process()?;
    let client = daemon_cli::connect_with(Reach::StartIfNeeded, ConnectAs::Frontend)
        .await?
        .client;
    // Before anything changes: a daemon too old to listen says so.
    apply(&client).await?;
    // The store this shell chose, which the daemon would not know.
    let chosen =
        (cli.config.is_some() || credential_store::environment_backend()?.is_some()).then_some(own);
    let serving = listen(&client, &paths, &plan, chosen).await?;
    if held.is_some() {
        setup::forget_moves(Some(plan.listen))?;
    }
    // The daemon may wait for it in a call that the next one waits for.
    drop(held);
    // Only now, as the daemon may make way for the service at any moment
    // from here on; the service's then listens by the same record.
    let kept_by = keep_running(&client, &paths).await;
    if let Some(warning) = firewall::warning(
        plan.listen,
        || service_program(&paths),
        || Some(serving.pid),
    )
    .await
    {
        eprintln!("{warning}");
    }
    let store = bridge_store::open_backend(&paths.home, serving.backend)?;
    issue_pairing(&*store, &plan.url, &args.token)?;
    let kept_by = kept_by.map_or_else(String::new, |unit| format!(" as {unit}"));
    eprintln!(
        "the bridge serves {}{kept_by}; paste the line above in Rho UI. It holds token {:?} and is shown only this once: running setup again replaces it. Pair more devices with `rho machines pair`.",
        plan.url, args.token
    );
    if let Some(warning) = serving.unreached {
        eprintln!("{warning}");
    }
    Ok(())
}

/// Has the daemon serve the bridge where `plan` says, and no longer where it
/// did; as before when it cannot.
async fn listen(
    client: &Client,
    paths: &DaemonPaths,
    plan: &Plan,
    chosen: Option<CredentialStoreBackend>,
) -> anyhow::Result<Serving> {
    let url = (plan.url != ws_url(plan.listen)?).then(|| plan.url.clone());
    let undo = record::change(&paths.state_dir, |record| {
        Undo::of(record, |record| {
            changes::begun(record, chosen).move_bridge(plan.listen, &plan.allow_hosts, url);
            Ok(())
        })
    })
    .context(NOT_CHANGED)?;
    let why = match serving(client, paths, plan.listen).await {
        Ok(serving) => return Ok(serving),
        Err(why) => why,
    };
    let put_back = record::change(&paths.state_dir, |record| {
        undo.apply(record);
        Ok(())
    });
    let undone = match put_back {
        Ok(()) => apply(client).await.map(drop),
        Err(error) => Err(error),
    };
    if let Err(error) = undone {
        tracing::warn!("could not undo setting up the bridge: {error:#}");
    }
    Err(why)
}

/// The bridge the daemon runs on `listen`, once it follows its record.
async fn serving(
    client: &Client,
    paths: &DaemonPaths,
    listen: SocketAddr,
) -> anyhow::Result<Serving> {
    let status = apply(client).await?;
    if !reached::has_address(listen.ip()) {
        anyhow::bail!("{}", address_gone(listen));
    }
    // One that says no more may still open: the check below waits for it.
    if let Err(Some(problem)) = opened(&status, listen) {
        anyhow::bail!("could not listen on {listen}; pass --http with a free port: {problem}");
    }
    match self_check::wait_serving(&paths.home, listen).await? {
        Check::Serving(serving) => Ok(serving),
        Check::AddressGone => anyhow::bail!("{}", address_gone(listen)),
        Check::NotServing => anyhow::bail!(
            "the rho daemon did not serve on {listen} within PROBE_TIMEOUT ({:?}); see {}",
            self_check::PROBE_TIMEOUT,
            paths.log_file.display()
        ),
    }
}

/// Turns rho's service on; its name, or `None` where nothing keeps rho
/// running, which it says.
async fn keep_running(client: &Client, paths: &DaemonPaths) -> Option<String> {
    let turned_on = client
        .request::<DaemonServiceOn>(&DaemonServiceOnParams::default())
        .await;
    match turned_on {
        Ok(answer) => {
            if let Some(text) = daemon_service::after_logout_text(answer.after_logout) {
                eprintln!("{text}");
            }
            let service = OwnService::of(paths).ok()?;
            Some(service.files().unit)
        }
        Err(error) => {
            tracing::warn!(%error, "could not turn the rho service on");
            eprintln!("rho won't come back by itself after a reboot");
            None
        }
    }
}

/// The daemon does not listen itself yet.
#[derive(Debug, thiserror::Error)]
#[error("the running rho daemon is an earlier rho; run `rho daemon restart`, then this again")]
struct EarlierDaemon;

/// Has the daemon follow its listen record.
pub(in crate::app) async fn apply(client: &Client) -> anyhow::Result<NetworkStatus> {
    match client
        .request::<DaemonNetworkApply>(&DaemonNetworkApplyParams::default())
        .await
    {
        Ok(answer) => Ok(answer.network),
        Err(ClientError::Rpc { error, .. })
            if error.error_code() == Some(ErrorCode::MethodNotFound) =>
        {
            Err(EarlierDaemon.into())
        }
        Err(ClientError::Rpc { error, .. }) => Err(anyhow::anyhow!(error.message)),
        Err(error) => Err(error.into()),
    }
}

/// The program rho's service runs, as the daemon does too once it moved there.
fn service_program(paths: &DaemonPaths) -> Option<PathBuf> {
    let state = OwnService::of(paths).ok().and_then(|own| own.state().ok());
    match state {
        Some(ServiceState::On { program }) => Some(program),
        Some(ServiceState::Off) | None => daemon_service::installed_rho().ok(),
    }
}

/// `rho daemon bridge pair`.
pub(super) async fn pair(name: &str) -> anyhow::Result<()> {
    let home = DaemonPaths::of_this_process()?.home;
    let bridge = match reached::reached(&home)? {
        // One set up on loopback, as for an ssh tunnel.
        Reached::Nowhere => reached::reached_from_here(&home)?,
        for_others => for_others,
    };
    let target = match bridge {
        Reached::At(target) => target,
        Reached::NotNow(address) => {
            let this = super::device_pair::machine_name();
            anyhow::bail!("{}", reached::not_now(&this, address))
        }
        Reached::Nowhere => {
            anyhow::bail!("no bridge is installed; pair with `rho machines pair`")
        }
    };
    let serving = match self_check::check(&home, target.listen).await? {
        Check::Serving(serving) => serving,
        Check::AddressGone => anyhow::bail!("{}", address_gone(target.listen)),
        Check::NotServing => anyhow::bail!(
            "no bridge on this rho home serves on {}; see `rho daemon status`",
            target.listen
        ),
    };
    let store = bridge_store::open_backend(&home, serving.backend)?;
    issue_pairing(&*store, &target.url, name)?;
    setup::say_paired(name, &target.url, serving.unreached);
    Ok(())
}

/// Has the daemon no longer serve the bridge; where it was to.
pub(super) async fn remove() -> anyhow::Result<Vec<DroppedBridge>> {
    let paths = DaemonPaths::of_this_process()?;
    let client = match daemon::connect(&paths, ConnectAs::Frontend.hello()).await {
        Ok(connection) => Some(connection.client),
        Err(ConnectError::NotRunning) => {
            listens_here(&paths)?;
            None
        }
        Err(error) => return Err(error.into()),
    };
    let dropped = record::change(&paths.state_dir, |record| {
        Ok(record
            .as_mut()
            .map(ListenRecord::drop_bridge)
            .unwrap_or_default())
    })
    .context(NOT_CHANGED)?;
    // Also where nothing changed: an earlier try may have got no further.
    if let Some(client) = client {
        match apply(&client).await {
            Err(error) if error.is::<EarlierDaemon>() && dropped.is_empty() => {}
            applied => {
                applied?;
            }
        }
    }
    Ok(dropped)
}
