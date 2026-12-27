//! A trigger in words: when it runs, how it stands, and what came of what
//! was asked of it. The tool, `rho triggers` and `/triggers` all say it so.

use std::time::Duration;

use chrono::{DateTime, TimeZone};
use rho_protocol::{
    ClientError, JobState, ListedTrigger, SessionId, Trigger, TriggerHold, TriggerItems,
    TriggerRunAnswer, TriggerTarget, TriggerTime,
};

use super::{
    lane::item_of,
    limits::{runs_a_day, LimitReached, RUNS_A_DAY},
};
use crate::{
    control_chars::{escape_controls, LineBreaks},
    permission::PermissionMode,
};

/// The time `every` or `at` names: `30m` or `1 day`, or `09:00`. Neither is
/// a trigger that runs only by hand.
///
/// # Errors
///
/// When both are given, or `every` is no duration in whole seconds. The
/// service checks the rest, as for a time any client sends.
pub(crate) fn time_of(
    every: Option<&str>,
    at: Option<&str>,
    once: Option<Option<&str>>,
) -> Result<Option<TriggerTime>, String> {
    let seconds = every
        .map(|every| {
            humantime::parse_duration(every.trim())
                .map(|duration| duration.as_secs())
                .map_err(|_| format!("`{every}` is not a time like 30m, 2h or 1day"))
        })
        .transpose()?;
    if let Some(once) = once {
        if at.is_some() {
            return Err("use either `once` or `at`".into());
        }
        let at = once
            .map(|value| {
                DateTime::parse_from_rfc3339(value)
                    .ok()
                    .filter(|time| time.timestamp_subsec_nanos() == 0)
                    .and_then(|time| u64::try_from(time.timestamp()).ok())
                    .ok_or_else(|| {
                        "use a timestamp with offset, such as 2026-12-27T09:00:00-08:00".to_owned()
                    })
            })
            .transpose()?;
        return Ok(Some(TriggerTime::Once {
            at,
            every_seconds: seconds,
        }));
    }
    match (seconds, at) {
        (None, None) => Ok(None),
        (None, Some(at)) => Ok(Some(TriggerTime::Daily {
            at: at.trim().to_owned(),
        })),
        (Some(seconds), None) => Ok(Some(TriggerTime::Every { seconds })),
        (Some(_), Some(_)) => {
            Err("a trigger runs either every so often or at a time of day".into())
        }
    }
}

fn local_time(at: u64) -> Option<DateTime<chrono::Local>> {
    DateTime::from_timestamp(i64::try_from(at).ok()?, 0)
        .map(|time| time.with_timezone(&chrono::Local))
}

/// `Every hour`, `Every 5 minutes`, `Every day at 09:00` or `By hand`.
pub(crate) fn when(time: Option<&TriggerTime>) -> String {
    match time {
        None => "By hand".into(),
        Some(TriggerTime::Every { seconds }) => every(*seconds),
        Some(TriggerTime::Daily { at }) => format!("Every day at {at}"),
        Some(TriggerTime::Once { at, every_seconds }) => {
            let date = at
                .and_then(local_time)
                .map(|time| time.format("%b %-d, %-I:%M %p").to_string());
            match (date, every_seconds) {
                (Some(date), None) => format!("Once · {date}"),
                (Some(date), Some(seconds)) => {
                    format!("First result · {} · Start at {date}", every(*seconds))
                }
                (None, Some(seconds)) => format!("First result · {}", every(*seconds)),
                (None, None) => "Once".into(),
            }
        }
        Some(_) => "At a time this Rho does not know".into(),
    }
}

/// When `trigger` runs, which it is, and what its new sessions open as if it
/// says so: `Every hour, as trigger ci-main, with agent reviewer, in Plan, a
/// session for each item`.
pub(crate) fn as_trigger(trigger: &Trigger) -> String {
    let time = when(trigger.when.as_ref());
    let agent = agent(trigger).map(|agent| format!("with {agent}"));
    let items = trigger
        .per_item
        .then(|| "a session for each item".to_owned());
    let opens = [agent, mode(trigger), items].into_iter().flatten();
    let opens: String = opens.map(|part| format!(", {part}")).collect();
    format!("{time}, as trigger {}{opens}", trigger.name)
}

/// `agent reviewer`, for one that names the agent of its new sessions.
fn agent(trigger: &Trigger) -> Option<String> {
    let agent = trigger.agent.as_ref()?;
    Some(format!("agent {agent}"))
}

/// `in Plan`, for one that names the mode of its new sessions.
fn mode(trigger: &Trigger) -> Option<String> {
    Some(match PermissionMode::try_from(trigger.permission_mode?) {
        Ok(mode) => format!("in {}", mode.label()),
        Err(_) => "in a mode this Rho does not know".to_owned(),
    })
}

/// [`as_trigger`] with the prompt, for a request that has no other place for
/// it: `Every hour, as trigger ci-main: "Look at CI."` An agent wrote the
/// prompt, so it comes last, quoted and escaped: nothing in it passes for
/// Rho's own words.
pub(crate) fn in_full(trigger: &Trigger) -> String {
    // Not `{:?}`, which also escapes parts of letters and of emoji.
    let prompt = trigger.prompt.replace('\\', r"\\").replace('"', r#"\""#);
    let prompt = escape_controls(&prompt, LineBreaks::Escape);
    format!("{}: \"{prompt}\"", as_trigger(trigger))
}

fn every(seconds: u64) -> String {
    for (unit, name) in [(24 * 60 * 60, "day"), (60 * 60, "hour"), (60, "minute")] {
        if seconds == unit {
            return format!("Every {name}");
        }
        if seconds != 0 && seconds.is_multiple_of(unit) {
            return format!("Every {} {name}s", seconds / unit);
        }
    }
    format!(
        "Every {}",
        humantime::format_duration(Duration::from_secs(seconds))
    )
}

/// When a run was, seen at `now`: `15:20`, or `15:20 · due 09:00` for a late
/// one. A time of another day than the one it is read beside has its date.
pub(super) fn ran_at<Z: TimeZone>(at: u64, due: Option<u64>, now: u64, zone: &Z) -> String {
    let ran = clock(at, now, zone);
    match due {
        None => ran,
        Some(due) => format!("{ran} · due {}", clock(due, at, zone)),
    }
}

/// How a trigger stands, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing<'a> {
    /// Its last run waits for a person's answer: for an approval in this
    /// mode, if its trigger's limit is what put it there.
    NeedsYou(Option<PermissionMode>),
    CheckFailed(&'a str),
    NotOpened(&'a str),
    Running,
    /// A run waits for its busy session.
    Waiting,
    /// The last turn in its last run's session failed, or a stop of Rho cut
    /// it off.
    Failed,
    Paused,
    LimitReached {
        limit: u32,
        /// The unix second it lasts until.
        until: u64,
    },
    Ready,
}

impl<'a> Standing<'a> {
    pub(crate) fn of(listed: &'a ListedTrigger) -> Self {
        let last = listed.last_run.as_ref().map(|run| run.state);
        let cut_off = last == Some(JobState::Interrupted) && last_run_failed(listed);
        let mode_limit = listed.last_run.as_ref().and_then(|run| run.mode_limit);
        match &listed.held {
            _ if last == Some(JobState::WaitingForInput) => {
                // A mode this rho does not know has no name to show.
                Self::NeedsYou(mode_limit.and_then(|mode| mode.try_into().ok()))
            }
            Some(TriggerHold::CheckFailed { message }) => Self::CheckFailed(message),
            Some(TriggerHold::NotOpened { message }) => Self::NotOpened(message),
            _ if last.is_some_and(JobState::in_progress) => Self::Running,
            Some(TriggerHold::Waiting) => Self::Waiting,
            _ if matches!(last, Some(JobState::Failed | JobState::TimedOut)) || cut_off => {
                Self::Failed
            }
            _ if listed.trigger.paused => Self::Paused,
            Some(TriggerHold::Limit { until }) => Self::LimitReached {
                limit: runs_a_day(&listed.trigger),
                until: *until,
            },
            None | Some(_) => Self::Ready,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::NeedsYou(_) => "Needs you",
            Self::CheckFailed(_) => "Check failed",
            Self::NotOpened(_) => "Not opened",
            Self::Running => "Running",
            Self::Waiting => "Waiting",
            Self::Failed => "Turn failed",
            Self::Paused => "Paused",
            Self::LimitReached { .. } => "Limit reached",
            Self::Ready => "Ready",
        }
    }

    /// What went wrong, or why it asks, if there is something to say.
    pub(crate) fn why<Z: TimeZone>(self, now: u64, zone: &Z) -> Option<String> {
        match self {
            Self::CheckFailed(message) | Self::NotOpened(message) => Some(message.to_owned()),
            Self::LimitReached { limit, until } => Some(format!(
                "{}; it may run again from {}",
                LimitReached::Runs { limit, until },
                clock(until, now, zone)
            )),
            Self::NeedsYou(Some(mode)) => Some(format!("{}, as its session was", mode.label())),
            Self::NeedsYou(None)
            | Self::Running
            | Self::Waiting
            | Self::Failed
            | Self::Paused
            | Self::Ready => None,
        }
    }
}

/// Whether the turn of its last run is the one that failed last.
fn last_run_failed(listed: &ListedTrigger) -> bool {
    match (&listed.last_run, &listed.last_failure) {
        (Some(last), Some(failure)) => (last.at, &last.session) == (failure.at, &failure.session),
        _ => false,
    }
}

/// `up to 200 a day`; `None` for the normal limit.
fn daily_limit(trigger: &Trigger) -> Option<String> {
    let limit = runs_a_day(trigger);
    (limit != RUNS_A_DAY).then(|| format!("up to {limit} a day"))
}

/// What its items have, when a trigger runs next and did last, when an earlier
/// run failed, its own limit, agent and mode, where, and whose agent added it.
/// What a narrow list may cut comes last.
pub(crate) fn facts<Z: TimeZone>(listed: &ListedTrigger, now: u64, zone: &Z) -> Vec<String> {
    let place = match &listed.trigger.target {
        TriggerTarget::Session { session } => format!("session {}", short(session)),
        TriggerTarget::Workspace { path } => {
            let new = match listed.trigger.per_item {
                true => "a session for each item",
                false => "new sessions",
            };
            format!("{new} in {}", crate::paths::display(path))
        }
        _ => "elsewhere".to_owned(),
    };
    let next = listed
        .next_run
        .map(|next| format!("next {}", clock(next, now, zone)));
    let last = listed
        .last_run
        .as_ref()
        .map(|run| format!("last {}", ran_at(run.at, run.due, now, zone)));
    let failed = listed
        .last_failure
        .as_ref()
        // Unless its standing says so.
        .filter(|_| !(last_run_failed(listed) && Standing::of(listed) == Standing::Failed))
        .map(|failure| format!("failed {}", clock(failure.at, now, zone)));
    let added_by = listed
        .added_by
        .as_ref()
        .map(|session| format!("added by session {}", short(session)));
    let start = match listed.trigger.when {
        Some(TriggerTime::Once { at: Some(at), .. }) => {
            local_time(at).map(|time| time.to_rfc3339())
        }
        _ => None,
    };
    let items = listed.items.iter().flat_map(items_shown);
    let facts = [
        start,
        next,
        last,
        failed,
        daily_limit(&listed.trigger),
        agent(&listed.trigger),
        mode(&listed.trigger),
        Some(place),
        added_by,
    ];
    items.chain(facts.into_iter().flatten()).collect()
}

/// `30 items: 4211, 4207, 4199, …`, `2 need you` and `12 lines waiting`, each if
/// there are any.
fn items_shown(items: &TriggerItems) -> impl Iterator<Item = String> {
    let need = if items.need_you == 1 { "needs" } else { "need" };
    let lines = if items.waiting_lines == 1 {
        "line"
    } else {
        "lines"
    };
    [
        (items.total, named(items.total as usize, &items.latest)),
        (items.need_you, format!("{} {need} you", items.need_you)),
        (
            items.waiting_lines,
            format!("{} {lines} waiting", items.waiting_lines),
        ),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(_, shown)| shown)
}

/// How many items there are, and the first three by name, so that a check whose
/// lines start with another word than an id is noticed.
fn named(total: usize, items: &[String]) -> String {
    let noun = if total == 1 { "item" } else { "items" };
    let more = if total > 3 { ", …" } else { "" };
    let first = items.iter().take(3).map(String::as_str);
    format!(
        "{total} {noun}: {}{more}",
        first.collect::<Vec<_>>().join(", ")
    )
}

/// The items `printed` names, each once.
fn items_in(printed: &str) -> String {
    let lines = printed.lines().filter(|line| !line.trim().is_empty());
    let mut items: Vec<String> = Vec::new();
    for item in lines.map(item_of) {
        if !items.contains(&item) {
            items.push(item);
        }
    }
    named(items.len(), &items)
}

fn short(session: &SessionId) -> String {
    session.as_str().chars().take(8).collect()
}

/// `Added trigger ci-main · Every hour`, and its own limit, agent and mode if
/// it has them.
pub(crate) fn added_line(trigger: &Trigger) -> String {
    let time = when(trigger.when.as_ref());
    let paused = if trigger.paused { " · Paused" } else { "" };
    let items = trigger
        .per_item
        .then(|| "a session for each item".to_owned());
    let own = [daily_limit(trigger), agent(trigger), mode(trigger), items];
    let own: String = own
        .iter()
        .flatten()
        .map(|own| format!(" · {own}"))
        .collect();
    format!("Added trigger {} · {time}{own}{paused}", trigger.name)
}

/// That `trigger` was added, with what its new check `printed`.
pub(crate) fn added(trigger: &Trigger, printed: Option<&str>) -> String {
    let added = added_line(trigger);
    match printed.map(str::trim_end) {
        None => added,
        Some("") => format!("{added}\nIts check printed nothing."),
        Some(printed) if matches!(trigger.when, Some(TriggerTime::Once { .. })) => {
            format!("{added}\nFirst result:\n{printed}")
        }
        Some(printed) if trigger.per_item => {
            let items = items_in(printed);
            format!("{added}\nIts check printed {items}. Nothing is sent for these lines. The next new line opens a session for its item:\n{printed}")
        }
        Some(printed) => {
            format!("{added}\nIts check printed this, which counts as seen:\n{printed}")
        }
    }
}

/// Why a request failed: a refusal in its own words, without the method and
/// code a person has no use for.
pub(crate) fn why_failed(error: ClientError) -> String {
    match error {
        ClientError::Rpc { error, .. } => error.message,
        error => error.to_string(),
    }
}

/// What came of running a trigger by hand.
pub(crate) fn ran(answer: &TriggerRunAnswer) -> String {
    match answer {
        TriggerRunAnswer::Started { session } => {
            format!("Session {} takes the run.", session.as_str())
        }
        TriggerRunAnswer::Waiting {
            session: Some(session),
        } => format!("The run waits for session {}.", session.as_str()),
        TriggerRunAnswer::Waiting { session: None } => {
            "The run waits for a new session.".to_owned()
        }
        TriggerRunAnswer::NothingNew => "There was nothing new, so nothing was sent.".to_owned(),
        _ => "It ran.".to_owned(),
    }
}

/// `at` as `zone`'s clocks show it, with its date unless `beside` has it too.
fn clock<Z: TimeZone>(at: u64, beside: u64, zone: &Z) -> String {
    let local = |at: u64| {
        let at = i64::try_from(at).ok()?;
        Some(
            DateTime::from_timestamp(at, 0)?
                .with_timezone(zone)
                .naive_local(),
        )
    };
    let Some(shown) = local(at) else {
        return "at an unknown time".into();
    };
    match local(beside).is_some_and(|beside| beside.date() == shown.date()) {
        true => shown.format("%H:%M"),
        false => shown.format("%b %-d %H:%M"),
    }
    .to_string()
}

#[cfg(test)]
#[path = "wording_tests.rs"]
mod tests;
