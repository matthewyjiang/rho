//! `rho daemon push setup`, `remove` and `test`: push's setup on this
//! machine. Setup and remove write the daemon's credential store, the one
//! its default config selects, whatever this shell's `RHO_CREDENTIAL_STORE`
//! says (#1779), then tell a running daemon to read it again
//! (`rho/device/push/reload`), so neither restarts the daemon or interrupts
//! a turn; with no daemon running, the next one reads it as it starts.

use std::{path::Path, sync::Arc};

use anyhow::Context as _;
use rho_protocol::{methods::DevicePushReload, DevicePushReloadParams, SessionId};

use super::{
    sender::Endpoints,
    setup::{self, ApnsSetup},
    trigger::{Category, Due},
    BridgeContext, Delivery, Notification, PushContext, Sent,
};
use crate::cli::DaemonPushCommand;
use rho_daemon_link::daemon::{ConnectAs, ConnectError, DaemonPaths};
use rho_sessions::credential_store::DaemonCredentialStore;

/// `rho daemon push`.
pub(crate) async fn push(command: &DaemonPushCommand) -> anyhow::Result<()> {
    let store = DaemonCredentialStore;
    match command {
        DaemonPushCommand::Setup {
            key,
            key_id,
            team_id,
            topic,
        } => {
            let pem = read_key(key)?;
            let apns = ApnsSetup::checked(pem, key_id.clone(), team_id.clone(), topic.clone())?;
            setup::save(&store, apns)?;
            println!("saved push setup for {topic} in the daemon's credential store");
            tell_daemon().await
        }
        DaemonPushCommand::Remove => {
            if setup::remove(&store)? {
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
    let client = match rho_daemon_link::daemon::connect(&paths, ConnectAs::Frontend.hello()).await {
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

/// `rho daemon push test`: sends a sample notification now to `device`, or
/// to every registered device, as the daemon would, and prints what APNs
/// answered for each.
async fn test(device: Option<&str>) -> anyhow::Result<()> {
    let sender = super::sender_from(&DaemonCredentialStore, Endpoints::apple())?
        .context("push is not set up; run `rho daemon push setup` first")?;
    // Where the devices registered: the bridge's store, not the daemon's.
    let context: Arc<dyn PushContext> = Arc::new(BridgeContext {
        rho_home: DaemonPaths::of_this_process()?.home,
    });
    let mut targets = super::read_targets(&context).await?;
    anyhow::ensure!(
        !targets.is_empty(),
        "no device is registered for push yet, or no bridge is running to read its devices from"
    );
    if let Some(device) = device {
        targets.retain(|target| target.device == device);
        anyhow::ensure!(
            !targets.is_empty(),
            "device {device:?} is not registered for push; `rho daemon token list` names the paired devices"
        );
    }
    // Sealed as a real one is, so the device's extension is tested too. It
    // names no session the daemon has, so an answer to it is refused.
    let due = Due {
        session: SessionId::new("rho-push-test"),
        request: rho_protocol::InputRequestId(0),
        fingerprint: Some(rho_protocol::AskFingerprint::new("rho-push-test")),
        category: Category::Question,
        question: "A test notification from rho daemon push test".to_owned(),
        choices: None,
    };
    let sample = Notification::request(&due, "Push test");
    let deliveries = super::send_to(&sample, targets, sender.as_ref(), &context).await;
    for Delivery { device, sent } in deliveries {
        println!("{device}: {}", describe(&sent));
    }
    Ok(())
}

fn describe(sent: &Sent) -> String {
    match sent {
        Sent::Delivered => "delivered to APNs".to_owned(),
        Sent::Unregistered => {
            "APNs says the device's token is no longer valid; its registration was dropped"
                .to_owned()
        }
        Sent::Failed(why) => format!("not delivered: {why}"),
    }
}
