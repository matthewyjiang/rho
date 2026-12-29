//! How `rho machines` words what it prints, in Rho UI's words
//! (`docs/mesh.md`): this machine, the machines linked with it as a tree,
//! each with one sentence per direction of what it may do, the devices
//! paired with it, and what it revoked or removed everywhere that some
//! machines have yet to. Pure: the caller gives the clock and the home
//! folder.

use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset};
use rho_protocol::{
    AwayReason, DaemonIdentity, Device, LinkGrant, LinkPath, LinkState, LinkedMachine,
    PendingRemoval, PendingRevoke, PendingRevokeState, PermissionMode,
};
use serde::Serialize;

use super::sync_text::SyncState;

/// What `rho machines` lists, and `--json` prints: this machine and where
/// it listens, whether it takes vouches, the machines linked with it, its
/// devices, and what it revoked or removed everywhere that some machines
/// have yet to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Listing {
    pub(super) this_machine: DaemonIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) url: Option<String>,
    /// Whether it accepts devices the machines linked with it vouch for;
    /// `None` from a daemon that takes no vouches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) vouch_accepted: Option<bool>,
    pub(super) machines: Vec<LinkedMachine>,
    /// Whether settings sync; `None` when the daemon can't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) sync: Option<SyncState>,
    /// The devices paired with it; `None` while its bridge, which keeps
    /// them, is not running, so they can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) devices: Option<Vec<Device>>,
    /// Each device it revoked everywhere that some machines have yet to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) revokes: Vec<PendingRevoke>,
    /// Each machine it removed from every machine that some have yet to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) removals: Vec<PendingRemoval>,
}

/// When the words are written, for times: now, in Unix seconds, and the
/// zone a person reads them in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    pub(crate) now: u64,
    pub(crate) zone: FixedOffset,
}

impl Clock {
    /// Now, in this machine's zone.
    pub(crate) fn local() -> Self {
        let now = chrono::Local::now();
        Self {
            now: u64::try_from(now.timestamp()).unwrap_or_default(),
            zone: *now.offset(),
        }
    }

    fn at(&self, secs: u64) -> DateTime<FixedOffset> {
        let secs = i64::try_from(secs).unwrap_or(i64::MAX);
        DateTime::from_timestamp(secs, 0)
            .unwrap_or_default()
            .with_timezone(&self.zone)
    }

    /// The day of `secs`: `Dec 7, 2026`.
    pub(crate) fn date(&self, secs: u64) -> String {
        self.at(secs).format("%b %-d, %Y").to_string()
    }

    /// The moment `secs`: `01:12` today, else `Dec 6, 18:40`.
    pub(crate) fn moment(&self, secs: u64) -> String {
        let at = self.at(secs);
        if at.date_naive() == self.at(self.now).date_naive() {
            at.format("%H:%M").to_string()
        } else {
            at.format("%b %-d, %H:%M").to_string()
        }
    }

    /// How long before now `secs` was: `3 days ago`.
    fn ago(&self, secs: u64) -> String {
        let past = self.now.saturating_sub(secs);
        let (count, unit) = match past {
            0..60 => return "just now".to_owned(),
            60..3600 => (past / 60, "minute"),
            3600..86_400 => (past / 3600, "hour"),
            _ => (past / 86_400, "day"),
        };
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {unit}{plural} ago")
    }
}

/// What the text is written for: the clock, and this machine's home
/// folder, which folders under it are written from as `~`.
#[derive(Clone, Debug)]
pub(crate) struct Reader {
    pub(crate) clock: Clock,
    pub(crate) home: Option<PathBuf>,
}

/// The tree `rho machines` prints: this machine, then each linked machine
/// with what each side may do, then the devices.
pub(super) fn listing(listing: &Listing, reader: &Reader) -> String {
    let this = &listing.this_machine.name;
    let listens = match (&listing.url, &listing.devices) {
        (Some(url), Some(_)) => format!("reached at {url}"),
        (Some(url), None) => {
            format!("bridge set up at {url}, but stopped; its devices show once it runs")
        }
        (None, Some(_)) => "bridge running, where rho has no record of".to_owned(),
        (None, None) => "no bridge for other machines to reach it".to_owned(),
    };
    let vouches = listing.vouch_accepted.map(vouch_setting);
    // Off is news only once there is a machine to sync with.
    let syncs = (listing.sync.as_ref())
        .filter(|sync| matches!(sync, SyncState::On { .. }) || !listing.machines.is_empty())
        .map(SyncState::here);
    let here = vouches.into_iter().chain(syncs).collect();
    let mut rows = vec![(format!("{this} (this machine)"), listens, here)];
    for machine in &listing.machines {
        let mut said = vec![may_here(machine, reader), may_there(machine, this)];
        let sync = listing.sync.as_ref();
        said.extend(sync.and_then(|sync| sync.there(&machine.identity.id)));
        rows.push((machine.name.clone(), state(machine, reader), said));
    }
    for device in listing.devices.iter().flatten() {
        rows.push((
            device.name.clone(),
            device_state(device, &listing.machines, reader),
            Vec::new(),
        ));
    }
    let width = rows
        .iter()
        .map(|(name, ..)| name.chars().count())
        .max()
        .unwrap_or(0)
        + 3;
    let mut text = String::new();
    let last = rows.len() - 1;
    for (at, (name, said, grants)) in rows.into_iter().enumerate() {
        let (branch, stem) = match at {
            0 => ("", ""),
            at if at == last => ("└─ ", "   "),
            _ => ("├─ ", "│  "),
        };
        let pad = width.saturating_sub(branch.chars().count());
        text.push_str(&format!("{branch}{name:<pad$}{said}\n"));
        for grant in grants {
            text.push_str(&format!("{stem}  {grant}\n"));
        }
    }
    if listing.machines.is_empty() {
        text.push_str("\nlink another machine with `rho machines link <host>`\n");
    }
    let pending = pending(listing, reader);
    if !pending.is_empty() {
        text.push('\n');
        text.push_str(&pending);
    }
    text
}

/// Whether this machine accepts devices the machines linked with it vouch
/// for, as one sentence.
pub(super) fn vouch_setting(accept: bool) -> String {
    if accept {
        "accepts devices vouched for by linked machines".to_owned()
    } else {
        "doesn't accept devices vouched for by linked machines; turn it on with `rho machines allow-vouched on`".to_owned()
    }
}

/// What this machine revoked or removed everywhere that some machines
/// have yet to: one heading each, then one line per machine with how it
/// stands and what a person does about it.
fn pending(listing: &Listing, reader: &Reader) -> String {
    let mut text = String::new();
    for revoke in &listing.revokes {
        let device = revoke
            .device
            .clone()
            .unwrap_or_else(|| revoke.client_id.to_string());
        text.push_str(&format!("revoking {device} everywhere\n"));
        for on in &revoke.pending_on {
            let name = &on.machine.name;
            let line = match &on.state {
                PendingRevokeState::Waiting { link } => {
                    format!("waiting for {name}, {}", link_state(link, name, &reader.clock))
                }
                PendingRevokeState::NeedsUpdate => needs_join_once(name),
                PendingRevokeState::Refused { message } => {
                    format!("{name} refused it: {message}; it is sent again after a wait")
                }
                PendingRevokeState::Unlinked { since } => format!(
                    "{name} was unlinked at {} before it revoked {device}; revoke it on {name} directly, then dismiss this with `rho machines dismiss {} {}`",
                    reader.clock.moment(*since),
                    shell_words::quote(&device),
                    shell_words::quote(name),
                ),
                _ => format!("{name}, in a state this rho does not know"),
            };
            text.push_str(&format!("  {line}\n"));
        }
    }
    for removal in &listing.removals {
        text.push_str(&format!(
            "removing {} from every machine\n",
            removal.machine.name
        ));
        for id in &removal.pending_on {
            let line = match super::by_id(&listing.machines, id) {
                Some(machine)
                    if !super::reported_join_once(machine)
                        && matches!(machine.state, LinkState::Online { .. }) =>
                {
                    format!(
                        "{} has not said yet whether it can take it; if this stays, {}",
                        machine.name,
                        needs_join_once(&machine.name)
                    )
                }
                Some(machine) => format!(
                    "waiting for {}, {}",
                    machine.name,
                    link_state(&machine.state, &machine.name, &reader.clock)
                ),
                None => format!("waiting for the machine {id}"),
            };
            text.push_str(&format!("  {line}\n"));
        }
    }
    text
}

/// That the machine `name` takes what this one does everywhere only once
/// it runs Rho 3.19, and what a person does.
fn needs_join_once(name: &str) -> String {
    format!("{name} needs Rho 3.19 to take it; update Rho there")
}

/// One linked machine, as `rho machines show` prints it.
pub(super) fn machine(machine: &LinkedMachine, this: &DaemonIdentity, reader: &Reader) -> String {
    let mut rows = vec![("id", machine.identity.id.to_string())];
    if machine.identity.name != machine.name {
        rows.push(("calls itself", machine.identity.name.clone()));
    }
    rows.push((
        "reached at",
        machine.url.clone().unwrap_or_else(|| {
            format!(
                "nowhere yet: {} has no bridge this machine knows of",
                machine.name
            )
        }),
    ));
    rows.push(("linked", reader.clock.date(machine.linked_at)));
    let mut text = format!("{}  {}\n", machine.name, state(machine, reader));
    for (label, value) in rows {
        text.push_str(&format!("  {label:<14}{value}\n"));
    }
    text.push_str(&format!("  {}\n", may_here(machine, reader)));
    text.push_str(&format!("  {}\n", may_there(machine, &this.name)));
    text
}

/// What `rho machines link` prints once linked with `machine`.
pub(super) fn linked(machine: &LinkedMachine, this: &str, reader: &Reader) -> String {
    format!(
        "linked {} and {}\n  {}\n  {}\nchange what {} may do here with `rho machines allow {}`\n",
        this,
        machine.name,
        may_here(machine, reader),
        may_there(machine, this),
        machine.name,
        machine.name,
    )
}

/// What `machine` may do on this machine, as one sentence.
pub(crate) fn may_here(machine: &LinkedMachine, reader: &Reader) -> String {
    grant_sentence(
        &machine.name,
        "here",
        &machine.may_here,
        reader.home.as_deref(),
    )
}

/// What this machine, `this`, may do on `machine`, as it last reported,
/// as one sentence.
pub(crate) fn may_there(machine: &LinkedMachine, this: &str) -> String {
    let place = format!("on {}", machine.name);
    match &machine.may_there {
        // Folders there are the other machine's, so its home is unknown.
        Some(grant) => format!(
            "{} (set on {})",
            grant_sentence(this, &place, grant, None),
            machine.name
        ),
        None => format!(
            "what {this} may do {place} is set on {}, which has not said yet",
            machine.name
        ),
    }
}

/// `who` may do `grant` at `place`: "mac may start sessions here, up to
/// bypass, in any folder".
pub(super) fn grant_sentence(
    who: &str,
    place: &str,
    grant: &LinkGrant,
    home: Option<&Path>,
) -> String {
    if !grant.sessions {
        return format!("{who} may only list, read and wait for sessions {place}");
    }
    let folders = match &grant.folders {
        None => "any folder".to_owned(),
        Some(folders) if folders.is_empty() => "no folder".to_owned(),
        Some(folders) => and_list(folders.iter().map(|folder| shown_folder(folder, home))),
    };
    format!(
        "{who} may start sessions {place}, up to {}, in {folders}",
        mode(grant.max_permission_mode)
    )
}

/// `mode` as `--up-to` takes it.
pub(super) fn mode(mode: PermissionMode) -> &'static str {
    rho_other_agents::permission::PermissionMode::try_from(mode)
        .map_or("a mode this rho does not know", |mode| mode.as_str())
}

/// `folder`, from `~` when it is under `home`.
pub(crate) fn shown_folder(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(under) if under.as_os_str().is_empty() => "~".to_owned(),
        Some(under) => format!("~/{}", under.display()),
        None => folder.display().to_string(),
    }
}

/// `a`, `a and b`, `a, b and c`; empty for no items.
pub(crate) fn and_list(items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.collect();
    match items.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Whose value it is that `machines` hold, as `mac's value`.
pub(crate) fn whose_value(machines: &[String]) -> String {
    match machines {
        [one] => format!("{one}'s value"),
        several => format!("the value of {}", and_list(several.iter().cloned())),
    }
}

/// Whether a linked machine and this one are connected, as words, and
/// that only it dials when this machine knows no bridge of it.
pub(super) fn state(machine: &LinkedMachine, reader: &Reader) -> String {
    let name = &machine.name;
    let mut said = link_state(&machine.state, name, &reader.clock);
    match machine.path {
        Some(LinkPath::Direct) => said.push_str(" · direct"),
        Some(LinkPath::Relayed) => said.push_str(" · relayed"),
        Some(_) | None => {}
    }
    if machine.url.is_none() {
        said.push_str(&format!(" · {name} dials"));
    }
    said
}

/// Whether the linked machine this machine calls `name` and this one are
/// connected, as `state` says, as words.
pub(crate) fn link_state(state: &LinkState, name: &str, clock: &Clock) -> String {
    match state {
        LinkState::Online {
            rtt_ms: Some(rtt_ms),
            ..
        } => format!("online · {rtt_ms} ms"),
        LinkState::Online { rtt_ms: None, .. } => "online".to_owned(),
        LinkState::Connecting => "connecting".to_owned(),
        LinkState::Asleep {
            since,
            reason: AwayReason::Stopping,
        } => format!("rho stopped there since {}", clock.moment(*since)),
        LinkState::Asleep {
            since,
            reason: AwayReason::Sleep,
        } => format!("asleep since {}", clock.moment(*since)),
        LinkState::Asleep { since, .. } => format!("away since {}", clock.moment(*since)),
        LinkState::Unreachable { since } => {
            format!("unreachable since {}", clock.moment(*since))
        }
        LinkState::NeedsUpdate { version } => format!("needs update (rho {version} there)"),
        LinkState::Unlinked { since } => format!(
            "unlinked by {name} since {}; unlink it here too",
            clock.moment(*since)
        ),
        _ => "in a state this rho does not know".to_owned(),
    }
}

/// A device's row: what it runs, whether it is connected, push, and
/// which of `machines` this machine knows it is on too.
fn device_state(device: &Device, machines: &[LinkedMachine], reader: &Reader) -> String {
    let mut said = vec!["device".to_owned()];
    said.extend(device.platform.clone());
    said.push(match (device.connected, device.last_seen) {
        (true, _) => "connected".to_owned(),
        (false, Some(seen)) => format!("last seen {}", reader.clock.ago(seen)),
        (false, None) => "never connected".to_owned(),
    });
    if device.push.is_some() {
        said.push("push".to_owned());
    }
    if !device.also_on.is_empty() {
        let names = device.also_on.iter().map(|id| {
            super::by_id(machines, id)
                .map_or_else(|| id.to_string(), |machine| machine.name.clone())
        });
        said.push(format!("also on {}", and_list(names)));
    }
    said.join(" · ")
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
