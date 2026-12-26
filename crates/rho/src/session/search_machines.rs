//! A search over several machines: what each is asked, how a linked machine
//! answers, and how the answers become one list.
//!
//! A score says how well a message matches beside the others of its own
//! index, so scores of two machines don't compare. The list takes each
//! machine's own order in turn instead: every machine's best session, then
//! every second best. An `offset` counts places in that list, so each
//! machine is asked for its first `offset + limit` sessions.

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use super::*;
use crate::{
    app::session_control::{addressed::qualified, EVERY_MACHINE},
    session::search_dates::show_exact,
};

/// The most bytes one machine answers another with.
//
// Tripwire: a session with its two excerpts is about 1 KB, so this is some
// 1,000 sessions, or 200 pages of the default five. It is well under what a
// message between daemons holds (`rho_protocol::MAX_LINE_BYTES`, 16 MiB).
pub(crate) const LINKED_BUDGET: usize = 1024 * 1024;

/// What one machine answered: this one, or the linked one of that name.
pub(crate) struct Answer {
    machine: Option<String>,
    page: MachinePage,
}

impl Answer {
    /// `result`, unless it is none of a search's, with what to say then.
    pub(crate) fn read(machine: Option<String>, result: Value) -> Result<Self, String> {
        match serde_json::from_value(result) {
            Ok(page) => Ok(Self { machine, page }),
            Err(error) => Err(match machine {
                Some(machine) => {
                    format!("{machine} answered in a form this rho can't read; update rho on both")
                }
                None => format!("this machine: {error}"),
            }),
        }
    }
}

#[derive(Deserialize)]
struct MachinePage {
    index: search_index::Refresh,
    total_sessions: usize,
    sessions: Vec<Group>,
}

impl Request {
    /// The machine a search names, by the name this one links it under, or
    /// `*` for every one.
    pub(crate) fn machine(&self) -> Option<&str> {
        match self {
            Self::Search { machine, .. } => machine.as_deref(),
            Self::Read { .. } => None,
        }
    }

    /// The handle a read takes, which names its linked machine first when it
    /// is another's.
    pub(crate) fn handle(&self) -> Option<&str> {
        match self {
            Self::Search { .. } => None,
            Self::Read { session, .. } => Some(session),
        }
    }

    /// It, reading the session this machine or the one it goes to knows by
    /// `handle`.
    pub(crate) fn of_handle(mut self, handle: String) -> Self {
        if let Self::Read { session, .. } = &mut self {
            *session = handle;
        }
        self
    }

    /// The machines a search covers, from a session in `cwd` whose history is
    /// in `root`; this one for a read, whose handle says where it goes.
    pub(crate) fn machines(&self, root: &Path, cwd: &Path) -> Machines {
        match self {
            Self::Search {
                machine: Some(machine),
                ..
            } if machine == EVERY_MACHINE => Machines::Every,
            Self::Search {
                machine: Some(machine),
                ..
            } => Machines::Named(machine.clone()),
            Self::Search {
                scope: Scope::Repo | Scope::Worktree | Scope::All,
                ..
            } => Machines::by_default(root, cwd),
            Self::Search {
                scope: Scope::Current,
                ..
            }
            | Self::Read { .. } => Machines::Here,
        }
    }

    /// Whether it asks for the session files changed outside rho as well.
    pub(crate) fn reconciles(&self) -> bool {
        match self {
            Self::Search { refresh, .. } | Self::Read { refresh, .. } => *refresh,
        }
    }
}

/// The arguments with which a linked machine is asked for a read, or each
/// machine for a search, whose answers [`merge`] puts together. The dates are
/// exact times, so a day is this machine's day everywhere.
pub(crate) fn for_each_machine(request: &Request) -> anyhow::Result<Map<String, Value>> {
    let arguments = match request {
        Request::Search {
            query,
            since,
            until,
            limit,
            offset,
            refresh,
            ..
        } => {
            let period = Period::new(*since, *until, &Local)?;
            let [since, until] = period.map_or([None, None], Period::exact);
            json!({
                "action": "search", "query": query, "scope": "all",
                "since": since, "until": until,
                "limit": offset.saturating_add(*limit), "refresh": refresh,
            })
        }
        Request::Read {
            session,
            anchor,
            start,
            chars,
            refresh,
            ..
        } => json!({
            "action": "read", "session": session, "anchor": anchor, "scope": "all",
            "start": start, "chars": chars, "refresh": refresh,
        }),
    };
    let Value::Object(arguments) = arguments else {
        unreachable!("both are objects")
    };
    Ok(arguments)
}

/// Answers what a linked machine asks, from the index as `refresh` left it:
/// whatever scope it names, all that [`Places::for_linked`] finds.
pub(crate) fn for_linked(
    connection: &mut Connection,
    root: &Path,
    request: Request,
    refresh: search_index::Refresh,
    cancellation: &CancellationToken,
) -> anyhow::Result<Value> {
    let asked = Asked {
        places: &Places::for_linked(root),
        current: "",
        times: Times::Exact,
    };
    let output = answer(
        connection,
        asked,
        request.in_scope(Scope::All),
        Context::new(refresh),
        LINKED_BUDGET,
        cancellation,
    )?;
    Ok(serde_json::from_str(&output)?)
}

/// The page `request` asks for, from what each machine gave for
/// [`for_each_machine`]. `gaps` names those that gave nothing.
pub(crate) fn merge(
    request: &Request,
    answers: Vec<Answer>,
    mut gaps: Gaps,
    budget: usize,
) -> anyhow::Result<String> {
    let Request::Search {
        since,
        until,
        limit,
        offset,
        ..
    } = request
    else {
        anyhow::bail!("a read is one machine's");
    };
    let mut index = search_index::Refresh::default();
    let mut total = 0;
    let mut lists = Vec::with_capacity(answers.len());
    for Answer { machine, page } in answers {
        index.reconciled |= page.index.reconciled;
        index.files_checked += page.index.files_checked;
        index.files_updated += page.index.files_updated;
        index.bytes_read += page.index.bytes_read;
        index.skipped_files += page.index.skipped_files;
        index.omitted_records += page.index.omitted_records;
        index.may_miss_recent |= page.index.may_miss_recent;
        total += page.total_sessions;
        if let Some(machine) = machine.as_ref().filter(|_| page.index.indexing) {
            gaps.still_indexing.push(format!(
                "{machine} is still reading its sessions, so hits there may be missing; search again later"
            ));
        }
        let sessions = page.sessions.into_iter().map(|group| match &machine {
            Some(machine) => on_machine(machine, group),
            None => group,
        });
        lists.push((
            page.total_sessions,
            sessions.collect::<Vec<_>>().into_iter(),
        ));
    }
    let mut page = Page::new(
        Sessions,
        Context::new(index),
        Scope::All,
        *offset,
        total,
        *limit,
        budget,
    );
    page.lacks(gaps);
    if total == 0 {
        page.found_nothing_in(Searched::in_period(Period::new(*since, *until, &Local)?));
    }
    let mut hits = in_turn(lists).into_iter().skip(*offset).take(*limit);
    let first = hits.next();
    anyhow::ensure!(
        first.is_some() || *offset >= total,
        "sessions search over machines: offset {offset} is past what one machine sends at once (LINKED_BUDGET = {LINKED_BUDGET} bytes); narrow the query"
    );
    for group in first.into_iter().chain(hits) {
        if !page.push(group)? {
            break;
        }
    }
    page.finish()
}

/// Every list's first item, then every second, and so on; each list comes
/// with how many items it has in all. It ends where a list that has more
/// didn't send its next, as what follows would be out of place.
fn in_turn<T>(mut lists: Vec<(usize, std::vec::IntoIter<T>)>) -> Vec<T> {
    let mut merged = Vec::new();
    for place in 0.. {
        let before = merged.len();
        for (total, items) in &mut lists {
            match items.next() {
                Some(item) => merged.push(item),
                None if place < *total => return merged,
                None => {}
            }
        }
        if merged.len() == before {
            break;
        }
    }
    merged
}

/// `group` of linked machine `machine`, named and dated as from here.
fn on_machine(machine: &str, mut group: Group) -> Group {
    group.session = qualified(machine, &group.session);
    group.id = qualified(machine, &group.id);
    for excerpt in &mut group.excerpts {
        excerpt.saved = excerpt
            .saved
            .take()
            .and_then(|saved| show_exact(&saved, &Local));
    }
    group
}

/// What linked machine `machine` answered a read with, its session named as
/// from here.
pub(crate) fn qualify_read(
    machine: &str,
    mut result: Value,
    budget: usize,
) -> anyhow::Result<String> {
    for key in ["session", "id"] {
        if let Some(Value::String(name)) = result.get_mut(key) {
            *name = qualified(machine, name);
        }
    }
    let output = serde_json::to_string(&result)?;
    ensure_budget(output.len(), budget)?;
    Ok(output)
}

#[cfg(test)]
#[path = "search_machines_tests.rs"]
mod tests;
