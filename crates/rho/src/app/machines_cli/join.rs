//! `rho machines pair --all` and `rho machines link --all`: joining every
//! machine linked with one, once (`docs/mesh.md`, "Vouching for a device"
//! and "Linking a new machine with all of them").
//!
//! `pair --all` pairs a device as `pair` does, then has this machine vouch
//! for it to each machine linked with it (`rho/device/vouch`), printing
//! each one's own pairing string for the device to redeem there. A machine
//! asleep or unreachable is asked again once it is online, as Rho UI does,
//! and one whose bridge isn't running, as while it starts, until it is;
//! any other refusal is said, naming the machine, why, and what to do.
//!
//! `link --all` links as `link` does, unless the machine is linked with
//! this one already, as named or as its link string says, so the same
//! command runs again once an asleep machine is online; waits for the two
//! to connect, then has this machine
//! link with every machine that one is linked with (`rho/mesh/link_all`),
//! saying what came of each. Each link is made whole or not at all.

use std::{
    io::{self, IsTerminal as _},
    time::{Duration, Instant},
};

use rho_protocol::{
    methods::{DeviceVouch, MeshLinkAll},
    Client, ClientError, DaemonFeature, DaemonId, DaemonIdentity, Device, DeviceClientId,
    DeviceVouchParams, ErrorCode, JoinOutcome, JoinedMachine, LinkState, LinkedMachine,
    MeshLinkAllParams, VouchRefusal, VouchedPairing,
};
use serde::{Deserialize, Serialize};

use super::{
    by_id, could_not, could_not_say, devices, link, machines, need, pair, qr, reported_join_once,
    text, Clock, Reader, WAIT_POLL,
};

/// The longest `link --all` waits for the machine it joins through to
/// connect with this one before asking it.
//
// Tripwire: the supervisor reads a new link from its store within
// STORE_POLL (5 s) and dials it then, which takes milliseconds on
// loopback. A first dial that fails gives up within CONNECT_TIMEOUT
// (10 s) and one answer step (30 s, `mesh::dial_budget`), and the next try
// starts 2 seconds later (the supervisor's MIN_BACKOFF): 47 s. 60 s leaves
// that try 13 s, hundreds of times what one takes.
pub(super) const JOIN_WAIT: Duration = Duration::from_secs(60);

/// `rho machines pair --all`, as the module says, naming the device
/// `name`, unless the device names itself.
pub(super) async fn pair_all(client: &Client, name: Option<String>) -> anyhow::Result<()> {
    let what = "pair a device with every machine";
    need(client, DaemonFeature::JoinOnce, what)?;
    let device = pair(client, name).await?;
    let Some(client_id) = device.client_id.clone() else {
        anyhow::bail!(
            "could not add {} to the machines linked with this one: its app sent no client id when it paired, so no machine can vouch for it; pair it on each machine with `rho machines pair` there",
            device.name
        );
    };
    let listed = machines(client, what).await?;
    let this = &listed.this_machine.name;
    if listed.machines.is_empty() {
        eprintln!("no other machine is linked with {this}");
        return Ok(());
    }
    let names: Vec<&str> = listed
        .machines
        .iter()
        .map(|machine| machine.name.as_str())
        .collect();
    eprintln!(
        "adding {} to the machines {this} is linked with: {}",
        device.name,
        names.join(", ")
    );
    // The names of the machines that said no, and those asked again.
    let mut refused: Vec<String> = Vec::new();
    let mut waiting: Vec<Waiting> = Vec::new();
    for machine in &listed.machines {
        match add(client, &device, &client_id, machine).await? {
            Added::Handed => {}
            Added::Waiting { on, why } => {
                let mut machine = Waiting {
                    id: machine.identity.id.clone(),
                    name: machine.name.clone(),
                    said: Vec::new(),
                };
                machine.say(on, &why, &device.name);
                waiting.push(machine);
            }
            Added::Refused => refused.push(machine.name.clone()),
        }
    }
    while !waiting.is_empty() {
        tokio::time::sleep(WAIT_POLL).await;
        let listed = machines(client, what).await?;
        let mut still = Vec::new();
        for mut waited in waiting {
            let name = &waited.name;
            let Some(machine) = by_id(&listed.machines, &waited.id) else {
                eprintln!(
                    "could not add {} to {name}: it is no longer linked with {this}",
                    device.name
                );
                refused.push(waited.name);
                continue;
            };
            match &machine.state {
                // Asked again once online.
                LinkState::Connecting
                | LinkState::Asleep { .. }
                | LinkState::Unreachable { .. } => {
                    still.push(waited);
                    continue;
                }
                // Online, asked now; in a state it won't leave alone, asked
                // now too, for this machine's daemon to say why not.
                _ => {}
            }
            match add(client, &device, &client_id, machine).await? {
                Added::Handed => {}
                Added::Waiting { on, why } => {
                    waited.say(on, &why, &device.name);
                    still.push(waited);
                }
                Added::Refused => refused.push(waited.name),
            }
        }
        waiting = still;
    }
    if refused.is_empty() {
        return Ok(());
    }
    anyhow::bail!(
        "could not add {} to {}, as said above",
        device.name,
        text::and_list(refused.into_iter())
    )
}

/// What came of asking this machine to vouch for a device to one machine.
enum Added {
    /// Its pairing string was printed.
    Handed,
    /// It could not answer now, but may once `on` changed: ask again then.
    /// `why` says so to a person.
    Waiting { on: WaitsOn, why: String },
    /// It said no, as printed.
    Refused,
}

/// What a machine that is asked again waits on.
#[derive(PartialEq, Eq)]
enum WaitsOn {
    /// Coming online.
    Link,
    /// Answering in time.
    Answer,
    /// The bridge there, where the device would redeem its string, or the
    /// one here, which knows the device. One comes up on its own while its
    /// machine starts, but one never set up, or saved by hand, needs a
    /// person, whom the daemon's words here tell what to do: once that is
    /// done, there may be more.
    Bridge(String),
}

/// A machine asked again until it hands out its string or says no.
struct Waiting {
    id: DaemonId,
    name: String,
    /// What a person was told it waits on, each once, however often it
    /// comes back.
    said: Vec<WaitsOn>,
}

impl Waiting {
    /// Says that `device` waits on `on`, as `why` says, unless it said so.
    fn say(&mut self, on: WaitsOn, why: &str, device: &str) {
        if !self.said.contains(&on) {
            let then = match &on {
                WaitsOn::Link | WaitsOn::Answer => {
                    format!("{device} gets its string then (Ctrl+C stops waiting)")
                }
                // Not every bridge can hand one out, as the words before say.
                WaitsOn::Bridge(_) => format!(
                    "{device} gets its string once a bridge can hand one out (Ctrl+C stops waiting, as when you pair by hand instead)"
                ),
            };
            eprintln!("{why}; {then}");
            self.said.push(on);
        }
    }
}

/// Whether `device` is still paired here, directly, as when it paired.
async fn still_paired(client: &Client, device: &Device) -> Result<bool, ClientError> {
    Ok(devices(client).await?.iter().any(|current| {
        current.name == device.name
            && current.client_id == device.client_id
            && current.paired_at == device.paired_at
            && current.vouched_by.is_none()
    }))
}

/// Has this machine vouch as `asked`, `None` once `device` is no longer
/// paired here. A vouch on the daemon's own socket needs no pairing, but
/// `pair --all` acts for the device it paired, so this checks before asking
/// and again before handing out the code.
async fn vouch_while_paired(
    client: &Client,
    device: &Device,
    asked: &DeviceVouchParams,
) -> Result<Option<VouchedPairing>, ClientError> {
    if !still_paired(client, device).await? {
        return Ok(None);
    }
    let vouched = client.request::<DeviceVouch>(asked).await?;
    Ok(still_paired(client, device).await?.then_some(vouched))
}

/// Has this machine vouch for `device`, of client `client_id`, to
/// `machine`, printing that machine's pairing string for it, or why there
/// is none. Fails when `device` is no longer paired here, or this machine's
/// daemon can't be asked.
async fn add(
    client: &Client,
    device: &Device,
    client_id: &DeviceClientId,
    machine: &LinkedMachine,
) -> anyhow::Result<Added> {
    let asked = DeviceVouchParams::new(machine.identity.id.as_str(), client_id.clone());
    let error = match vouch_while_paired(client, device, &asked).await {
        Ok(Some(vouched)) => {
            hand_out(&device.name, &machine.name, &vouched);
            return Ok(Added::Handed);
        }
        Ok(None) => anyhow::bail!(
            "{} is no longer paired here as before; stopping `rho machines pair --all`",
            device.name
        ),
        Err(ClientError::Rpc { error, .. }) => error,
        Err(error) => {
            return Err(could_not(
                &format!("add {} to {}", device.name, machine.name),
                error,
            ))
        }
    };
    let name = &machine.name;
    let waiting = match VouchRefusal::of(&error) {
        Some(VouchRefusal::Unavailable { state }) if comes_online(&state) => Some((
            WaitsOn::Link,
            format!(
                "waiting for {name} ({}) to come online",
                text::link_state(&state, name, &Clock::local())
            ),
        )),
        Some(VouchRefusal::NoAnswer) => Some((
            WaitsOn::Answer,
            format!("{name} did not answer in time; asking it again until it does"),
        )),
        // The daemon's words say what to do about it.
        None if error.error_code() == Some(ErrorCode::BridgeNotSetUp) => Some((
            WaitsOn::Bridge(error.message.clone()),
            format!(
                "waiting for a bridge to add {} to {name}: {}",
                device.name, error.message
            ),
        )),
        _ => None,
    };
    if let Some((on, why)) = waiting {
        return Ok(Added::Waiting { on, why });
    }
    // The daemon's words name the machine, why, and what to do.
    eprintln!(
        "could not add {} to {}: {}",
        device.name, machine.name, error.message
    );
    Ok(Added::Refused)
}

/// Whether a machine whose link is in `state` may take a vouch once it is
/// online, without a person doing anything first.
fn comes_online(state: &LinkState) -> bool {
    match state {
        LinkState::Online { .. }
        | LinkState::Connecting
        | LinkState::Asleep { .. }
        | LinkState::Unreachable { .. } => true,
        LinkState::NeedsUpdate { .. } | LinkState::Unlinked { .. } => false,
        // A state a newer daemon names: said, not waited on.
        _ => false,
    }
}

/// Prints `machine`'s pairing string for `device`: what to do with it on
/// stderr, and the string, as a QR code too in a terminal, on stdout, one
/// line each, for a script to read.
fn hand_out(device: &str, machine: &str, vouched: &VouchedPairing) {
    let until = Clock::local().moment(vouched.expires_at);
    eprintln!("{machine}: give {device} this string; it works once, until {until}");
    if io::stdout().is_terminal() {
        if let Some(code) = qr(&vouched.pairing) {
            println!("{code}");
        }
    }
    println!("{}", vouched.pairing);
}

/// What `rho machines link TARGET --all` did, and `--json` prints: the link
/// with the machine TARGET names, then what came of each machine that one
/// is linked with.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct LinkedAll {
    /// The machine TARGET names.
    machine: LinkedMachine,
    /// Whether the two were linked before.
    already_linked: bool,
    #[serde(flatten)]
    pub(super) others: Others,
}

/// What came of linking with the machines another one is linked with.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Others {
    Asked {
        others: Vec<OtherMachine>,
    },
    /// They could not be asked for, as `error` says; the link with the
    /// machine itself stands.
    NotAsked {
        error: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OtherMachine {
    /// The machine, as it names itself.
    pub(crate) machine: DaemonIdentity,
    #[serde(flatten)]
    pub(crate) result: OtherResult,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub(crate) enum OtherResult {
    Linked {
        link: Box<LinkedMachine>,
    },
    AlreadyLinked {
        link: Box<LinkedMachine>,
    },
    /// `message` names the machine, why, and what to do; `refusal` is why
    /// it made no link code, when that is what went wrong.
    NotLinked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<VouchRefusal>,
        message: String,
    },
}

/// `rho machines link TARGET --all`, as the module says, running `rho`
/// over ssh to link a HOST; as one JSON document with `json`.
pub(super) async fn link_all(
    client: &Client,
    reader: &Reader,
    target: &str,
    json: bool,
    rho: Option<&str>,
) -> anyhow::Result<()> {
    need(client, DaemonFeature::JoinOnce, "link with every machine")?;
    let (machine, already_linked) = link_via(client, target, rho).await?;
    let this = link::this_name(client);
    if !json {
        // Said before the wait for the two to connect.
        if already_linked {
            println!("{this} and {} were linked already", machine.name);
        } else {
            print!("{}", text::linked(&machine, this, reader));
        }
    }
    let joined = link_others(client, &machine).await;
    if !json {
        return say_others(this, &machine.name, joined?);
    }
    let (others, failed) = match joined {
        Ok(others) => {
            let failed = not_linked(&others);
            (Others::Asked { others }, failed)
        }
        Err(error) => {
            let said = error.to_string();
            (Others::NotAsked { error: said }, Err(error))
        }
    };
    let all = LinkedAll {
        machine,
        already_linked,
        others,
    };
    println!("{}", serde_json::to_string_pretty(&all)?);
    failed
}

/// The machine `target` names, linked with this one now, and whether it
/// was before.
async fn link_via(
    client: &Client,
    target: &str,
    rho: Option<&str>,
) -> anyhow::Result<(LinkedMachine, bool)> {
    let listed = machines(client, "link with every machine").await?;
    if let Ok(machine) = super::linked(&listed, target) {
        return Ok((machine.clone(), true));
    }
    let pairing = link::link_string_for(client, target, rho).await?;
    // Run again with the host or string that linked the two; a string
    // minted over ssh for it then goes unused, and expires.
    match link::minted_by(&pairing).and_then(|id| by_id(&listed.machines, id)) {
        Some(machine) => Ok((machine.clone(), true)),
        None => Ok((link::redeem(client, pairing).await?, false)),
    }
}

/// Links this machine with every machine `via` is linked with, once the
/// two are connected: what came of each.
async fn link_others(client: &Client, via: &LinkedMachine) -> anyhow::Result<Vec<OtherMachine>> {
    let what = format!("link with every machine {} is linked with", via.name);
    connected(client, &via.identity.id, &what).await?;
    let joined = client
        .request::<MeshLinkAll>(&MeshLinkAllParams::new(via.identity.id.as_str()))
        .await
        .map_err(|error| could_not(&what, error))?;
    let this = link::this_name(client);
    let mut others = Vec::with_capacity(joined.machines.len());
    let mut current = None;
    for JoinedMachine {
        machine, outcome, ..
    } in joined.machines
    {
        let name = &machine.name;
        let result = match outcome {
            JoinOutcome::Linked { link } => OtherResult::Linked { link },
            JoinOutcome::Refused {
                refusal: VouchRefusal::AlreadyLinked,
                ..
            } => {
                // The other end still lists us. Our links can change
                // during the wait, so check this end now, once.
                let local = match &current {
                    Some(local) => local,
                    None => current.insert(machines(client, "check existing links").await),
                };
                let message = match local.as_ref().map(|list| by_id(&list.machines, &machine.id)) {
                    Ok(Some(link)) => {
                        let link = Box::new(link.clone());
                        others.push(OtherMachine {
                            machine,
                            result: OtherResult::AlreadyLinked { link },
                        });
                        continue;
                    }
                    Ok(None) => format!("could not link {name}: it already lists {this}; check `rho machines` on both machines"),
                    Err(error) => format!("could not verify the link with {name}: {error}"),
                };
                OtherResult::NotLinked {
                    refusal: Some(VouchRefusal::AlreadyLinked),
                    message,
                }
            }
            // Each message names the machine, why, and what to do.
            JoinOutcome::Refused { refusal, message } => OtherResult::NotLinked {
                refusal: Some(refusal),
                message: format!("could not link with {name}: {message}"),
            },
            JoinOutcome::Failed { message } => OtherResult::NotLinked {
                refusal: None,
                message: format!("could not link with {name}: {message}"),
            },
            // An outcome a newer daemon names.
            _ => OtherResult::NotLinked {
                refusal: None,
                message: format!("could not tell whether {this} linked with {name}: the daemon here answered in a way this rho can't read; run `rho machines` to see"),
            },
        };
        others.push(OtherMachine { machine, result });
    }
    Ok(others)
}

/// Prints what came of each of `others`, the machines `via` is linked with.
fn say_others(this: &str, via: &str, others: Vec<OtherMachine>) -> anyhow::Result<()> {
    if others.is_empty() {
        println!("{via} has no other direct links");
        return Ok(());
    }
    eprintln!("--all only checks {via}'s direct links; for another machine's links, run `rho machines link <machine> --all`");
    let mut linked_any = false;
    for other in &others {
        match &other.result {
            OtherResult::Linked { link } => {
                println!("linked {this} and {}", link.name);
                linked_any = true;
            }
            OtherResult::AlreadyLinked { link } => {
                println!("{this} and {} were linked already", link.name);
            }
            OtherResult::NotLinked { message, .. } => eprintln!("{message}"),
        }
    }
    if linked_any {
        println!(
            "each new link may start sessions both ways, up to bypass, in any folder; change what one may do here with `rho machines allow <machine>`"
        );
    }
    not_linked(&others)
}

/// Fails, naming them, when some of `others` aren't linked with this one.
fn not_linked(others: &[OtherMachine]) -> anyhow::Result<()> {
    let names: Vec<String> = others
        .iter()
        .filter(|other| matches!(other.result, OtherResult::NotLinked { .. }))
        .map(|other| other.machine.name.clone())
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    anyhow::bail!(
        "could not confirm links with {}: see the reasons above",
        text::and_list(names.into_iter())
    )
}

/// Waits, at most [`JOIN_WAIT`], until this machine and the machine `id`
/// are connected and it said whether it takes this one's vouches, as it
/// does once the two exchanged what each lets the other do. An older rho
/// never says, so once the wait is up a connected machine is asked all the
/// same, and its answer says why it can't. Otherwise `could not {what}`,
/// with why and what to do.
async fn connected(client: &Client, id: &DaemonId, what: &str) -> anyhow::Result<()> {
    let started = Instant::now();
    loop {
        let listed = machines(client, what).await?;
        let Some(machine) = by_id(&listed.machines, id) else {
            return Err(could_not_say(
                what,
                &format!("the machine {id} is no longer linked with this one"),
            ));
        };
        let name = &machine.name;
        let state = || text::link_state(&machine.state, name, &Clock::local());
        let again = format!("run `rho machines link {name} --all`");
        let waited = started.elapsed() >= JOIN_WAIT;
        let why = match &machine.state {
            LinkState::Online { .. } if reported_join_once(machine) || waited => {
                return Ok(());
            }
            LinkState::Online { .. } => None,
            // Just linked, or a connection that dropped as the two
            // connected: the supervisor dials again at once.
            LinkState::Connecting | LinkState::Unreachable { .. } if !waited => None,
            LinkState::Connecting | LinkState::Unreachable { .. } => {
                tracing::warn!(%name, limit = ?JOIN_WAIT, waited = ?started.elapsed(), "timed out waiting for the link");
                Some(format!("can't reach {name}; check that it's awake and online, then {again}"))
            }
            LinkState::Asleep { .. } => Some(format!(
                "{name} is not online ({}); once it is, {again}",
                state()
            )),
            LinkState::NeedsUpdate { version } => Some(format!(
                "{name} runs rho {version}, which can't link with every machine; update Rho on {name}, then {again}"
            )),
            LinkState::Unlinked { .. } => Some(format!(
                "{name} unlinked this machine; run `rho machines unlink {name}` here, then link the two again with `rho machines link <host or string> --all`"
            )),
            // A state a newer daemon names.
            _ => Some(format!(
                "{name} is {}; run `rho machines` to see how it stands",
                state()
            )),
        };
        if let Some(why) = why {
            return Err(could_not_say(what, &why));
        }
        tokio::time::sleep(WAIT_POLL).await;
    }
}
