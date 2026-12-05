//! `rho daemon push setup`, `remove` and `test`: push's setup on this
//! machine. Setup and remove write the credential store, then tell a
//! running daemon to read it again (`rho/device/push/reload`), so neither
//! restarts the daemon or interrupts a turn; with no daemon running, the
//! next one reads it as it starts.

use std::path::Path;

use anyhow::Context as _;
use rho_protocol::{methods::DevicePushReload, DevicePushReloadParams, SessionId};

use super::{
    sender::Endpoints,
    setup::{self, ApnsSetup},
    trigger::{Category, Due},
    PushContext, Target,
};
use crate::{
    app::{
        config_repository::ConfigRepository,
        daemon_http::{device_pair::machine_name, devices},
    },
    cli::{Cli, DaemonPushCommand},
    credential_store::UntrackedCredentialStore,
    daemon::{ConnectAs, ConnectError, DaemonPaths},
};

/// `rho daemon push`.
pub(crate) async fn push(command: &DaemonPushCommand, cli: &Cli) -> anyhow::Result<()> {
    ConfigRepository::new(cli.config.clone()).open_credential_store()?;
    match command {
        DaemonPushCommand::Setup {
            key,
            key_id,
            team_id,
            topic,
        } => {
            let pem = read_key(key)?;
            let apns = ApnsSetup::checked(pem, key_id.clone(), team_id.clone(), topic.clone())?;
            setup::save(apns)?;
            println!("saved push setup for {topic} in the credential store");
            tell_daemon().await
        }
        DaemonPushCommand::Remove => {
            if setup::remove()? {
                println!(
                    "removed push setup; no device gets notifications until it is set up again"
                );
            } else {
                println!("push was not set up");
            }
            tell_daemon().await
        }
        DaemonPushCommand::Test { device } => test(device.as_deref()).await,
    }
}

/// Reads a `.p8` file, refusing one that is not a PEM private key.
fn read_key(path: &Path) -> anyhow::Result<String> {
    let pem = std::fs::read_to_string(path)
        .with_context(|| format!("could not read --key {}", path.display()))?;
    anyhow::ensure!(
        pem.contains("-----BEGIN PRIVATE KEY-----"),
        "--key {} is not an APNs .p8 key (a PEM private key)",
        path.display()
    );
    Ok(pem)
}

/// Tells a running daemon to read push's setup again; none running is
/// fine, as the next reads it at start.
async fn tell_daemon() -> anyhow::Result<()> {
    let paths = DaemonPaths::of_this_process()?;
    let client = match crate::daemon::connect(&paths, ConnectAs::Frontend.hello()).await {
        Ok(connection) => connection.client,
        Err(ConnectError::NotRunning) => {
            println!("no daemon is running; the next one starts with this setup");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let reloaded = client
        .request::<DevicePushReload>(&DevicePushReloadParams::default())
        .await
        .context("the running daemon did not take the new setup; restart it with `rho daemon restart` when no turn is under way")?;
    println!(
        "the running daemon has push {}; clients see it at their next connection",
        if reloaded.on { "on" } else { "off" }
    );
    Ok(())
}

/// The CLI's own context: the devices registered now, this machine's name.
struct CliContext;

impl PushContext for CliContext {
    fn targets(&self) -> anyhow::Result<Vec<Target>> {
        devices::push_targets(&UntrackedCredentialStore)
    }

    fn unregister(&self, device: &str, token: &str) -> anyhow::Result<()> {
        devices::drop_dead_push(device, token).map(drop)
    }

    fn machine(&self) -> String {
        machine_name()
    }

    fn grace(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = std::time::Duration> + Send + '_>> {
        Box::pin(std::future::ready(std::time::Duration::ZERO))
    }
}

/// `rho daemon push test`: sends a sample notification now to `device`, or
/// to every registered device, as the daemon would.
async fn test(device: Option<&str>) -> anyhow::Result<()> {
    let sender = super::sender_from(&UntrackedCredentialStore, Endpoints::apple())?
        .context("push is not set up; run `rho daemon push setup` first")?;
    let context = CliContext;
    let mut targets = context.targets()?;
    if let Some(device) = device {
        targets.retain(|target| target.device == device);
        anyhow::ensure!(
            !targets.is_empty(),
            "device {device:?} is not registered for push; `rho daemon token list` names the paired devices"
        );
    }
    anyhow::ensure!(!targets.is_empty(), "no device is registered for push yet");
    let due = Due {
        session: SessionId::new("rho-push-test"),
        request: rho_protocol::InputRequestId(0),
        category: Category::Question,
        question: "A test notification from rho daemon push test".to_owned(),
        choices: None,
    };
    let content = due.content("Push test");
    let machine = context.machine();
    for target in targets {
        let body = super::body(&machine, &due, content.as_ref(), &target.key);
        let sent = sender
            .send(super::sender::Outgoing {
                device_token: target.token.clone(),
                environment: target.environment,
                body,
                collapse_id: "rho-push-test".to_owned(),
            })
            .await;
        println!("{}: {}", target.device, describe(&sent));
        super::report(sent, &target, &context);
    }
    Ok(())
}

fn describe(sent: &super::Sent) -> String {
    match sent {
        super::Sent::Delivered => "delivered to APNs".to_owned(),
        super::Sent::Unregistered => {
            "APNs says the device's token is no longer valid; its registration was dropped"
                .to_owned()
        }
        super::Sent::Failed(why) => format!("not delivered: {why}"),
    }
}
