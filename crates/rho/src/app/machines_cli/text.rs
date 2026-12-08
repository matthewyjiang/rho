//! How `rho machines` words what it prints, in Rho UI's words
//! (`docs/mesh.md`): this machine, the machines linked with it as a tree,
//! each with one sentence per direction of what it may do, and the devices
//! paired with it. Pure: the caller gives the clock and the home folder.

use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset};
use rho_protocol::{
    AwayReason, DaemonIdentity, Device, LinkGrant, LinkPath, LinkState, LinkedMachine,
    PermissionMode,
};
use serde::Serialize;

/// What `rho machines` lists, and `--json` prints: this machine and where
/// it listens, the machines linked with it, and its devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Listing {
    pub(super) this_machine: DaemonIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) url: Option<String>,
    pub(super) machines: Vec<LinkedMachine>,
    /// The devices paired with it; `None` while its bridge, which keeps
    /// them, is not running, so they can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) devices: Option<Vec<Device>>,
}

/// When the words are written, for times: now, in Unix seconds, and the
/// zone a person reads them in.
#[derive(Clone, Copy, Debug)]
pub(super) struct Clock {
    pub(super) now: u64,
    pub(super) zone: FixedOffset,
}

impl Clock {
    /// Now, in this machine's zone.
    pub(super) fn local() -> Self {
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
    pub(super) fn date(&self, secs: u64) -> String {
        self.at(secs).format("%b %-d, %Y").to_string()
    }

    /// The moment `secs`: `01:12` today, else `Dec 6, 18:40`.
    pub(super) fn moment(&self, secs: u64) -> String {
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
pub(super) struct Reader {
    pub(super) clock: Clock,
    pub(super) home: Option<PathBuf>,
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
    let mut rows = vec![(format!("{this} (this machine)"), listens, Vec::new())];
    for machine in &listing.machines {
        let grants = vec![may_here(machine, reader), may_there(machine, this)];
        rows.push((machine.name.clone(), state(machine, reader), grants));
    }
    for device in listing.devices.iter().flatten() {
        rows.push((
            device.name.clone(),
            device_state(device, reader),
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
    text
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
pub(super) fn may_here(machine: &LinkedMachine, reader: &Reader) -> String {
    grant_sentence(
        &machine.name,
        "here",
        &machine.may_here,
        reader.home.as_deref(),
    )
}

/// What this machine, `this`, may do on `machine`, as it last reported,
/// as one sentence.
fn may_there(machine: &LinkedMachine, this: &str) -> String {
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
        Some(folders) => and_list(folders.iter().map(|folder| shown_folder(folder, home))),
    };
    format!(
        "{who} may start sessions {place}, up to {}, in {folders}",
        mode(grant.max_permission_mode)
    )
}

/// `mode` as `--up-to` takes it.
pub(super) fn mode(mode: PermissionMode) -> &'static str {
    crate::permission::PermissionMode::try_from(mode)
        .map_or("a mode this rho does not know", |mode| mode.as_str())
}

/// `folder`, from `~` when it is under `home`.
fn shown_folder(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(under) if under.as_os_str().is_empty() => "~".to_owned(),
        Some(under) => format!("~/{}", under.display()),
        None => folder.display().to_string(),
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.collect();
    match items.as_slice() {
        [] => "no folder".to_owned(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Whether a linked machine and this one are connected, as words, and
/// that only it dials when this machine knows no bridge of it.
pub(super) fn state(machine: &LinkedMachine, reader: &Reader) -> String {
    let clock = &reader.clock;
    let name = &machine.name;
    let mut said = match &machine.state {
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
    };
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

/// A device's row: what it runs, whether it is connected, and push.
fn device_state(device: &Device, reader: &Reader) -> String {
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
    said.join(" · ")
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
