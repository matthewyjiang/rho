//! `rho machines`: this machine, the machines linked with it, and the
//! devices paired with it, in the words of Rho UI's Machines page
//! (`docs/mesh.md`). Every subcommand asks this rho home's daemon, starting
//! one when none runs, as a person's frontend: linking, unlinking, changing
//! what a machine may do and pairing each act for a person.

mod everywhere;
mod join;
mod link;
mod prompt;
mod sync;
mod sync_text;
mod text;

use std::{
    io::{self, IsTerminal, Write as _},
    path::PathBuf,
};

use rho_protocol::{
    methods::{DeviceList, DevicePair, DeviceRevoke, DeviceRevokes, MeshRename},
    Client, ClientError, DaemonFeature, DaemonId, Device, DeviceKind, DeviceListParams,
    DevicePairParams, DevicePairResponse, DeviceRevokeParams, DeviceRevokesParams, ErrorCode,
    LinkGrantFolders, LinkedMachine, MeshGrantUpdateParams, MeshListResponse, MeshListenResponse,
    MeshRenameParams, PermissionMode,
};

use crate::cli::MachinesCommand;
use rho_daemon_link::daemon::ConnectAs;
use rho_daemon_link::daemon_connect::{self, Reach};
use rho_daemon_link::machines_client::{
    by_id, could_not, could_not_say,
    labels::{grant_sentence, Clock, Reader},
    listen_quietly, listening_notes, machines, older_daemon,
    steps::{change_access, list, unlink_machine},
    wait_for, WAIT_POLL,
};
use rho_daemon_link::machines_sync::View;
use sync_text::SyncState;
use text::Listing;

/// `rho machines`: runs `command`, or lists, as `--json` says.
pub(super) async fn run(command: Option<MachinesCommand>, json: bool) -> anyhow::Result<()> {
    let command = command.unwrap_or(MachinesCommand::List { json });
    let connection =
        daemon_connect::connect_with(Reach::StartIfNeeded, ConnectAs::Frontend).await?;
    let client = &connection.client;
    let reader = Reader {
        clock: Clock::local(),
        home: rho_other_agents::paths::home_dir(),
    };
    match command {
        MachinesCommand::List { json } => {
            let listing = listing(client).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
            } else {
                print!("{}", text::listing(&listing, &reader));
            }
        }
        MachinesCommand::Show { machine, json } => {
            let what = format!("show {machine}");
            let listed = machines(client, &what).await?;
            let found = linked(&listed, &machine).map_err(|why| could_not_say(&what, &why))?;
            if json {
                println!("{}", serde_json::to_string_pretty(found)?);
            } else {
                print!("{}", text::machine(found, &listed.this_machine, &reader));
            }
        }
        MachinesCommand::Link {
            target,
            json,
            rho,
            all,
        } => {
            if all {
                let target = target.expect("clap requires a target with --all");
                join::link_all(client, &reader, &target, json, rho.as_deref()).await?;
            } else {
                link::run(client, &reader, target, json, rho.as_deref()).await?;
            }
        }
        MachinesCommand::Allow {
            machine,
            up_to,
            folders,
            any_folder,
            no_sessions,
        } => {
            let change = GrantChange {
                up_to,
                folders,
                any_folder,
                no_sessions,
            };
            allow(client, &reader, &machine, change).await?;
        }
        MachinesCommand::Unlink {
            machine,
            yes,
            everywhere: false,
        } => unlink(client, &machine, yes).await?,
        MachinesCommand::Unlink {
            machine,
            yes,
            everywhere: true,
        } => everywhere::unlink(client, &machine, yes).await?,
        MachinesCommand::Pair {
            name, json: true, ..
        } => pair_json(client, name).await?,
        MachinesCommand::Pair {
            name, all: false, ..
        } => {
            pair(client, name).await?;
        }
        MachinesCommand::Pair {
            name, all: true, ..
        } => join::pair_all(client, name).await?,
        MachinesCommand::Unpair {
            device,
            everywhere: false,
            ..
        } => unpair(client, &device).await?,
        MachinesCommand::Unpair {
            device,
            everywhere: true,
            yes,
        } => everywhere::unpair(client, &device, yes).await?,
        MachinesCommand::AllowVouched { setting } => {
            everywhere::allow_vouched(client, setting).await?;
        }
        MachinesCommand::Dismiss { device, machine } => {
            everywhere::dismiss(client, &device, &machine).await?;
        }
        MachinesCommand::Sync { command, json } => {
            sync::run(client, &reader, command, json).await?;
        }
        MachinesCommand::Rename { name } => {
            let renamed = client
                .request::<MeshRename>(&MeshRenameParams::new(name))
                .await
                .map_err(|error| could_not("rename this machine", error))?;
            println!("renamed this machine {}", renamed.this_machine.name);
        }
    }
    Ok(())
}

/// What `rho machines` lists: this machine, the machines linked with it,
/// and the devices paired with it, but not the linked machines' own
/// credentials, which are machines rather than devices; and what this
/// machine revoked or removed everywhere that some machines have yet to.
async fn listing(client: &Client) -> anyhow::Result<Listing> {
    let mesh = list(client).await?;
    let revokes = if has(client, DaemonFeature::JoinOnce) {
        client
            .request::<DeviceRevokes>(&DeviceRevokesParams::default())
            .await
            .map_err(|error| could_not("list the revokes still pending", error))?
            .revokes
    } else {
        Vec::new()
    };
    let devices = match client
        .request::<DeviceList>(&DeviceListParams::default())
        .await
    {
        Ok(listed) => Some(listed.devices),
        // The bridge, which keeps the devices, is not running.
        Err(ClientError::Rpc { error, .. })
            if error.error_code() == Some(ErrorCode::BridgeNotSetUp) =>
        {
            None
        }
        Err(error) => return Err(could_not("list devices", error)),
    };
    let sync = if has(client, DaemonFeature::SharedSetup) {
        match View::read(client).await {
            Ok(view) => Some(SyncState::of(&view)),
            Err(error) => {
                eprintln!("could not read whether settings sync: {error}");
                None
            }
        }
    } else {
        None
    };
    Ok(Listing {
        sync,
        this_machine: mesh.this_machine,
        url: mesh.url,
        vouch_accepted: mesh.vouch_accepted,
        machines: mesh.machines,
        removals: mesh.removals,
        revokes,
        devices: devices.map(|devices| {
            devices
                .into_iter()
                .filter(|device| device.kind != Some(DeviceKind::Peer))
                .collect()
        }),
    })
}

/// Whether `machine` said, once connected, that it vouches and joins once,
/// as each rho of 3.19 or later does: its `vouch_accepted`, which is absent
/// until it reports, so as much for an older rho as for a newer one that
/// has not said yet. A connection only tells the two apart in time.
fn reported_join_once(machine: &LinkedMachine) -> bool {
    machine.vouch_accepted.is_some()
}

/// The machine linked as `listed` says whose daemon id is `name`, or else
/// that this machine calls `name`, as the daemon finds one; or why there
/// is none.
fn linked<'a>(listed: &'a MeshListResponse, name: &str) -> Result<&'a LinkedMachine, String> {
    let mut machines = listed.machines.iter();
    match DaemonId::new(name) {
        Ok(id) => machines.find(|machine| machine.identity.id == id),
        Err(_) => machines.find(|machine| machine.name == name),
    }
    .ok_or_else(|| {
        format!(
            "{name} is not linked with {}; `rho machines` lists the machines that are",
            listed.this_machine.name
        )
    })
}

/// What `rho machines allow` changes; what it does not name stays.
struct GrantChange {
    up_to: Option<PermissionMode>,
    folders: Vec<PathBuf>,
    any_folder: bool,
    no_sessions: bool,
}

/// `rho machines allow`: changes what `name` may do here, and says what it
/// may do now.
async fn allow(
    client: &Client,
    reader: &Reader,
    name: &str,
    change: GrantChange,
) -> anyhow::Result<()> {
    let what = format!("change what {name} may do");
    need(client, DaemonFeature::GrantUpdates, &what)?;
    let listed = machines(client, &what).await?;
    let machine = linked(&listed, name).map_err(|why| could_not_say(&what, &why))?;
    // Only what the person named, so the daemon keeps every other part of
    // the grant as it is then, a part this rho does not know included.
    let mut update = MeshGrantUpdateParams::new(machine.identity.id.to_string())
        .with_sessions(!change.no_sessions);
    if let Some(mode) = change.up_to {
        update = update.with_max_permission_mode(mode);
    }
    if change.any_folder {
        update = update.with_folders(LinkGrantFolders::Any);
    } else if !change.folders.is_empty() {
        // The daemon checks each is a folder there, and keeps it canonical.
        let folders = change
            .folders
            .iter()
            .map(std::path::absolute)
            .collect::<io::Result<Vec<_>>>()?;
        update = update.with_folders(LinkGrantFolders::Only { folders });
    }
    let set = change_access(client, name, &update).await?;
    println!(
        "{}",
        grant_sentence(&machine.name, "here", &set, reader.home.as_deref())
    );
    Ok(())
}

/// `rho machines unlink`: forgets `name`, after asking unless `yes`.
async fn unlink(client: &Client, name: &str, yes: bool) -> anyhow::Result<()> {
    let what = format!("unlink {name}");
    let listed = machines(client, &what).await?;
    let machine = linked(&listed, name).map_err(|why| could_not_say(&what, &why))?;
    let target = name;
    let name = &machine.name;
    let question = format!(
        "unlink {name}? it can no longer start or drive sessions here, and this machine forgets how to reach it [y/N] "
    );
    if !go_ahead(yes, &question, &format!("left {name} linked"), &what)? {
        return Ok(());
    }
    if unlink_machine(client, target, &machine.identity.id).await? {
        println!("unlinked {name}; {name} forgot this machine too");
    } else {
        println!(
            "unlinked {name}; {name} shows this machine as unlinked once the two connect, until you run `rho machines unlink {}` there",
            listed.this_machine.id
        );
    }
    Ok(())
}

/// Whether to go ahead with `what`: `yes`, the person's `--yes`, or else
/// their answer to `question`, printing `left` when it is no.
fn go_ahead(yes: bool, question: &str, left: &str, what: &str) -> anyhow::Result<bool> {
    if yes {
        return Ok(true);
    }
    let answer = confirm(question).map_err(|why| could_not_say(what, &why))?;
    if !answer {
        println!("{left}");
    }
    Ok(answer)
}

/// Asks `question` at the terminal: whether the person said yes. Without a
/// terminal to ask at, why not.
fn confirm(question: &str) -> Result<bool, String> {
    if !prompt::Person::can_answer() {
        return Err("pass --yes to do it without a terminal to ask at".to_owned());
    }
    print!("{question}");
    io::stdout().flush().map_err(|error| error.to_string())?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

/// Whether this machine's daemon names `feature` in its hello.
fn has(client: &Client, feature: DaemonFeature) -> bool {
    client.daemon_features().contains(&feature)
}

/// `could not {what}` unless this machine's daemon [`has`] `feature`,
/// saying what a person does.
fn need(client: &Client, feature: DaemonFeature, what: &str) -> anyhow::Result<()> {
    if has(client, feature) {
        return Ok(());
    }
    Err(older_daemon(what))
}

/// `rho machines pair --json`: has this machine listen, mints a device's
/// pairing string, and prints it, without waiting for the device.
async fn pair_json(client: &Client, name: Option<String>) -> anyhow::Result<()> {
    let what = "pair a device";
    listen(client, what).await?;
    let paired = device_pairing(client, name, what).await?;
    println!("{}", serde_json::to_string_pretty(&paired)?);
    Ok(())
}

/// `rho machines pair`: has this machine listen, mints a device's pairing
/// string, and waits for the device to take it: the device that paired.
async fn pair(client: &Client, name: Option<String>) -> anyhow::Result<Device> {
    let what = "pair a device";
    listen(client, what).await?;
    let before = devices(client)
        .await
        .map_err(|error| could_not(what, error))?;
    let paired = device_pairing(client, name.clone(), what).await?;
    let until = Clock::local().moment(paired.expires_at);
    eprintln!(
        "scan it in Rho on the phone, or paste the string there; it works once, until {until}"
    );
    if io::stdout().is_terminal() {
        if let Some(code) = qr(&paired.pairing) {
            println!("{code}");
        }
    }
    println!("{}", paired.pairing);
    eprintln!("waiting for a device… (Ctrl+C stops waiting; the string stays good until {until})");
    let device = wait_for(
        paired.expires_at,
        &format!("could not {what}: no device took the string before it expired; run `rho machines pair` again"),
        || async {
            let now = devices(client)
                .await
                .map_err(|error| could_not(what, error))?;
            Ok(newly_paired(&before, &now, name.as_deref()).cloned())
        },
    )
    .await?;
    let platform = device
        .platform
        .as_deref()
        .map(|platform| format!(" ({platform})"))
        .unwrap_or_default();
    println!("paired {}{platform}", device.name);
    Ok(device)
}

/// A device's pairing string minted here, for a device `name` unless it
/// names itself; `could not {what}` otherwise.
async fn device_pairing(
    client: &Client,
    name: Option<String>,
    what: &str,
) -> anyhow::Result<DevicePairResponse> {
    let params = name.map_or_else(DevicePairParams::unnamed, DevicePairParams::named);
    client
        .request::<DevicePair>(&params)
        .await
        .map_err(|error| could_not(what, error))
}

/// The devices paired now.
async fn devices(client: &Client) -> Result<Vec<Device>, ClientError> {
    Ok(client
        .request::<DeviceList>(&DeviceListParams::default())
        .await?
        .devices)
}

/// The device that paired between `before` and `now`: one named `name`,
/// paired again, or else one that was not there.
fn newly_paired<'a>(
    before: &[Device],
    now: &'a [Device],
    name: Option<&str>,
) -> Option<&'a Device> {
    now.iter().find(|device| {
        let earlier = before.iter().find(|old| old.name == device.name);
        match (name, earlier) {
            (Some(name), Some(earlier)) => {
                device.name == name && device.paired_at > earlier.paired_at
            }
            (Some(name), None) => device.name == name,
            (None, earlier) => earlier.is_none() && device.kind != Some(DeviceKind::Peer),
        }
    })
}

/// `rho machines unpair`: unpairs `device`, but not a linked machine,
/// whose credential the device list also holds, as unlinking does.
//
// The daemon refuses that itself once peer tokens are kept apart
// (rho-3a(b)); this check can go then.
async fn unpair(client: &Client, device: &str) -> anyhow::Result<()> {
    let what = format!("unpair {device}");
    let paired = devices(client)
        .await
        .map_err(|error| could_not(&what, error))?;
    if paired
        .iter()
        .any(|paired| paired.name == device && paired.kind == Some(DeviceKind::Peer))
    {
        return Err(could_not_say(
            &what,
            &format!(
                "{device} is a linked machine, not a device; unlink it with `rho machines unlink`"
            ),
        ));
    }
    let revoked = client
        .request::<DeviceRevoke>(&DeviceRevokeParams::new(device))
        .await
        .map_err(|error| could_not(&what, error))?;
    if !revoked.revoked {
        anyhow::bail!(
            "could not {what}: no device of that name is paired; `rho machines` lists the devices that are"
        );
    }
    println!("unpaired {device}");
    Ok(())
}

/// Has this machine listen for other machines and devices, saying so when
/// that turned its bridge on, with what a person should know about it;
/// `could not {what}` with what a person does otherwise.
async fn listen(client: &Client, what: &str) -> anyhow::Result<MeshListenResponse> {
    let listening = listen_quietly(client, what).await?;
    for note in listening_notes(&listening) {
        eprintln!("{note}");
    }
    Ok(listening)
}

/// `text` as a QR code drawn in text, light on dark so a terminal with a
/// dark background shows dark modules on light, as a camera reads them;
/// none for a text too long for one.
fn qr(text: &str) -> Option<String> {
    use qrcode::render::unicode::Dense1x2;

    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<Dense1x2>()
            .dark_color(Dense1x2::Light)
            .light_color(Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    )
}
