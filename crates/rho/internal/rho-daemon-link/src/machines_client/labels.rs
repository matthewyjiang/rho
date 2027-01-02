//! Machine and permission labels shared by both frontends.
use crate::version::this_rho_is_older_than;
use chrono::{DateTime, FixedOffset};
use rho_other_agents::paths::shown_folder;
use rho_protocol::{AwayReason, LinkGrant, LinkState, LinkedMachine, PermissionMode};
use std::path::{Path, PathBuf};

/// When the words are written, for times: now, in Unix seconds, and the
/// zone a person reads them in.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pub now: u64,
    pub zone: FixedOffset,
}

impl Clock {
    /// Now, in this machine's zone.
    pub fn local() -> Self {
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
    pub fn date(&self, secs: u64) -> String {
        self.at(secs).format("%b %-d, %Y").to_string()
    }

    /// The moment `secs`: `01:12` today, else `Dec 6, 18:40`.
    pub fn moment(&self, secs: u64) -> String {
        let at = self.at(secs);
        if at.date_naive() == self.at(self.now).date_naive() {
            at.format("%H:%M").to_string()
        } else {
            at.format("%b %-d, %H:%M").to_string()
        }
    }

    /// How long before now `secs` was: `3 days ago`.
    pub fn ago(&self, secs: u64) -> String {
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
pub struct Reader {
    pub clock: Clock,
    pub home: Option<PathBuf>,
}

/// What `machine` may do on this machine, as one sentence.
pub fn may_here(machine: &LinkedMachine, reader: &Reader) -> String {
    grant_sentence(
        &machine.name,
        "here",
        &machine.may_here,
        reader.home.as_deref(),
    )
}

/// What this machine, `this`, may do on `machine`, as it last reported,
/// as one sentence.
pub fn may_there(machine: &LinkedMachine, this: &str) -> String {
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
pub fn grant_sentence(who: &str, place: &str, grant: &LinkGrant, home: Option<&Path>) -> String {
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
fn mode(mode: PermissionMode) -> &'static str {
    rho_other_agents::permission::PermissionMode::try_from(mode)
        .map_or("a mode this rho does not know", |mode| mode.as_str())
}

/// `a`, `a and b`, `a, b and c`; empty for no items.
pub fn and_list(items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.collect();
    match items.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Whose value it is that `machines` hold, as `mac's value`.
pub fn whose_value(machines: &[String]) -> String {
    match machines {
        [one] => format!("{one}'s value"),
        several => format!("the value of {}", and_list(several.iter().cloned())),
    }
}

/// Whether the linked machine this machine calls `name` and this one are
/// connected, as `state` says, as words.
pub fn link_state(state: &LinkState, name: &str, clock: &Clock) -> String {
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
        LinkState::NeedsUpdate { version } if this_rho_is_older_than(version) => {
            format!("needs update here (rho {version} there)")
        }
        LinkState::NeedsUpdate { version } => format!("needs update (rho {version} there)"),
        LinkState::Unlinked { since } => format!(
            "unlinked by {name} since {}; unlink it here too",
            clock.moment(*since)
        ),
        _ => "in a state this rho does not know".to_owned(),
    }
}
