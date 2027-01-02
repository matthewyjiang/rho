//! The session catalog: the saved sessions a person can resume, as a
//! frontend lists, renames, and deletes them, so ACP's `session/list` and
//! `session/delete` (#1670) and the TUI's list of sessions need not read
//! session files themselves. Resuming one is [`super::SESSION_ATTACH`],
//! which reopens a saved session the daemon has not loaded.

use std::{num::NonZeroU32, ops::Range, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{MessageId, SessionId, SessionMark, ToolCallId};

/// List the sessions a person can resume, newest first, a page at a time.
pub const SESSION_LIST: &str = "rho/session/list";
/// List the sessions [`SESSION_LIST`] lists, with the same params and
/// paging, each with the agent it runs as, the session that started it,
/// and its mark: what a client that groups sessions under the one that
/// started them, or sorts them by their marks, reads. A daemon from before
/// this method answers [`crate::ErrorCode::MethodNotFound`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold agent, parent, mark and engine into SessionSummary and remove rho/session/list_detailed.
///
/// [`SessionSummary`] is not `#[non_exhaustive]`, so a field is a major
/// change; until then this method sends its rows with those fields beside
/// them.
pub const SESSION_LIST_DETAILED: &str = "rho/session/list_detailed";
/// Notification to local job followers: a session was marked, titled or
/// deleted, or the linked sessions changed.
pub const REMOTE_SESSIONS_CHANGED: &str = "rho/session/remote_changed";

/// Reread [`SESSION_LIST_DETAILED`]: the first page has the latest `remote`
/// and `remote_by_holder` rows, and any page may have changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RemoteSessionsChangedParams {}
/// Find the saved sessions whose conversation holds every word of a
/// query, newest first, a page at a time. Searches the sessions
/// [`SESSION_LIST`] lists, in the branch of each that an attach replays. A
/// daemon from before this method answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_SEARCH: &str = "rho/session/search";
/// List the sessions one saved session owns, which [`SESSION_LIST`] leaves
/// out, newest first, a page at a time: see [`SessionOwnedParams`]. A
/// daemon from before this method answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_OWNED: &str = "rho/session/owned";
/// Set a saved session's title.
pub const SESSION_RENAME: &str = "rho/session/rename";
/// Delete a saved session, with its subagents' and forks' sessions. Sessions it started through session control stay.
pub const SESSION_DELETE: &str = "rho/session/delete";

/// Params of [`SESSION_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionListParams {
    /// Only the sessions saved in this workspace, an absolute path,
    /// resolved through symlinks as [`super::SESSION_NEW`] resolves its
    /// `cwd`; absent lists every workspace's. A path that does not resolve
    /// to a directory lists none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The [`SessionListResponse::next_cursor`] of the page before; absent
    /// for the first page. A cursor the daemon did not issue is refused as
    /// [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The most sessions the page holds: 100 when absent, and at most the
    /// daemon's limit, 1000, which the error refusing a larger one names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<NonZeroU32>,
}

/// Params of [`SESSION_OWNED`]: the sessions `session` owns, whose files
/// deleting it deletes: its subagents' and its forks', in any workspace and
/// whether or not that workspace still exists, but not theirs, nor the
/// sessions it started through session control, which [`SESSION_LIST`]
/// lists. A workflow node's session belongs to its workflow run, not to the
/// session that started the run, so no session owns it. A client lists a
/// parent's children with it once their jobs are no longer listed. The
/// answer is a [`SessionOwnedResponse`], paged as [`SESSION_LIST`]'s; a
/// `session` nothing is saved under is [`crate::ErrorCode::SessionNotFound`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionOwnedParams {
    pub session: SessionId,
    /// The [`SessionOwnedResponse::next_cursor`] of the page before; absent
    /// for the first page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The most sessions the page holds, as for [`SESSION_LIST`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<NonZeroU32>,
}

impl SessionOwnedParams {
    /// The first page of the sessions `session` owns, of the default size.
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            cursor: None,
            limit: None,
        }
    }
}

/// Result of [`SESSION_OWNED`]: a page of the sessions a session owns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionOwnedResponse {
    pub sessions: Vec<OwnedSession>,
    /// The cursor of the next page, as [`SessionListResponse::next_cursor`];
    /// absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl SessionOwnedResponse {
    /// Builds it from each of its fields.
    pub fn new(sessions: Vec<OwnedSession>, next_cursor: Option<String>) -> Self {
        Self {
            sessions,
            next_cursor,
        }
    }
}

/// One session [`SESSION_OWNED`] lists, and what it is to its owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct OwnedSession {
    /// The session as [`SESSION_LIST_DETAILED`] shows it.
    pub session: DetailedSessionSummary,
    pub owned_as: OwnedAs,
}

impl OwnedSession {
    /// Builds it from each of its fields.
    pub fn new(session: DetailedSessionSummary, owned_as: OwnedAs) -> Self {
        Self { session, owned_as }
    }
}

/// What a session [`SESSION_OWNED`] lists is to the session that owns it.
/// Protocol minors may add kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OwnedAs {
    /// A subagent its owner's `agent` tool ran; while a daemon runs it,
    /// its job's role is [`super::ChildRole::Delegated`].
    Subagent,
    /// A fork of its owner, a side conversation a client opened beside it
    /// ([`super::SESSION_FORK`]).
    Fork,
    /// A kind a newer daemon sends that this crate does not know, or a
    /// session saved by a newer Rho; daemons never send it for a session
    /// this one saved.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Result of [`SESSION_LIST`]. Following `next_cursor` never lists a session
/// twice, nor skips one when others are deleted between pages; a session
/// saved during the walk moves ahead of the cursor and is missed, so list
/// again from the first page for a fresh view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionListResponse {
    pub sessions: Vec<SessionSummary>,
    /// The cursor of the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// One session, as [`SESSION_LIST`] reports it. Only sessions with a saved
/// prompt whose workspace still exists are listed, and not those a program
/// ran: `rho run`'s, subagents', and workflow nodes'. [`SESSION_OWNED`]
/// lists a session's subagents' and forks'.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionSummary {
    pub session: SessionId,
    /// The workspace the session was saved in, which an attach reopens it
    /// in.
    pub cwd: PathBuf,
    /// The directories the session added beside its workspace, as last
    /// saved, those since removed left out.
    pub added_dirs: Vec<PathBuf>,
    /// The session's title; absent until it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The session's first user message as plain text on one line, its
    /// Markdown left out and cut at a word to 80 characters, which an
    /// untitled session is labelled with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_user_message: Option<String>,
    /// The session's last user message, cut like `first_user_message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_message: Option<String>,
    /// Unix time, in seconds, of the session's last save. The compaction of
    /// a quiet session does not count.
    pub updated_at: u64,
}

/// Result of [`SESSION_LIST_DETAILED`]: a page of [`SESSION_LIST`]'s, its
/// rows detailed. Goes at the next major with [`SESSION_LIST_DETAILED`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionListDetailedResponse {
    pub sessions: Vec<DetailedSessionSummary>,
    /// The cursor of the next page, as [`SessionListResponse::next_cursor`];
    /// absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// On the first page only: the sessions this daemon's sessions started
    /// on linked machines through session control, as this daemon last
    /// heard of them, whether or not those machines are reachable now, so a
    /// client folds each under the session that started it. Only those
    /// whose starting session works in [`SessionListParams::cwd`], when the
    /// list names one. Empty from a daemon that does not name
    /// [`super::DaemonFeature::Mesh`].
    ///
    /// NEXT_MAJOR(rho-protocol): list another machine's sessions in SessionListDetailedResponse::sessions, named by SessionAddress, and remove remote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote: Vec<RemoteSessionSummary>,
    /// On the first page of a list that names no
    /// [`SessionListParams::cwd`] only: the sessions this daemon's outside
    /// agents, holding no session here, started on linked machines through
    /// session control, as this daemon last heard of them, so a client
    /// lists each under its holder. Empty from a daemon that does not name
    /// [`super::DaemonFeature::MachineStarter`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_by_holder: Vec<super::HolderRemoteSession>,
    /// On the first page only: of the later pages, every session a client that
    /// puts each under the one that started it needs to show what a person
    /// sees at once. Those are the main rows, unless their mark puts them
    /// away: leads, and those no listed session started; and the starters, at
    /// any depth, of this page's sessions and of those at work. Newest first;
    /// empty when they are more than [`SessionListParams::limit`], and from an
    /// earlier daemon. Each comes again on its own page, and that row wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top: Vec<DetailedSessionSummary>,
}

impl SessionListDetailedResponse {
    /// Builds it from each of its fields but [`Self::remote`],
    /// [`Self::remote_by_holder`] and [`Self::top`], which
    /// [`Self::with_remote`], [`Self::with_remote_by_holder`] and
    /// [`Self::with_top`] set.
    pub fn new(sessions: Vec<DetailedSessionSummary>, next_cursor: Option<String>) -> Self {
        Self {
            sessions,
            next_cursor,
            remote: Vec::new(),
            remote_by_holder: Vec::new(),
            top: Vec::new(),
        }
    }

    /// It, listing `top` ([`Self::top`]).
    #[must_use]
    pub fn with_top(self, top: Vec<DetailedSessionSummary>) -> Self {
        Self { top, ..self }
    }

    /// It, listing `remote_by_holder` ([`Self::remote_by_holder`]).
    #[must_use]
    pub fn with_remote_by_holder(self, remote_by_holder: Vec<super::HolderRemoteSession>) -> Self {
        Self {
            remote_by_holder,
            ..self
        }
    }

    /// It, listing `remote` ([`Self::remote`]).
    #[must_use]
    pub fn with_remote(self, remote: Vec<RemoteSessionSummary>) -> Self {
        Self { remote, ..self }
    }
}

/// A session of a linked machine that a session of this daemon started
/// through session control, as [`SessionListDetailedResponse::remote`]
/// lists it: what this daemon last heard of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct RemoteSessionSummary {
    /// The session, on its machine.
    pub address: super::SessionAddress,
    /// What this machine calls that machine, as when it last heard of the
    /// session.
    pub machine: String,
    /// The session of this daemon that started it.
    pub parent: SessionId,
    /// Its workspace on its machine, as it was started in.
    pub cwd: PathBuf,
    /// Its title, as last heard; absent until this daemon heard one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its job's state, as last heard; absent until this daemon heard one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<super::JobState>,
    /// Unix time, in seconds, when this daemon last heard of it.
    pub updated_at: u64,
    /// Unix time, in seconds, since when this daemon hears no more of it,
    /// as the two machines were unlinked then, on either side; absent while
    /// they are linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached_since: Option<u64>,
    /// The child's job on its machine, as last heard on a live link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<super::JobSummary>,
}

impl RemoteSessionSummary {
    /// Session `address`, of the machine this one calls `machine`, which
    /// `parent` started in `cwd`, last heard of at `updated_at`, with no
    /// title or state heard yet.
    pub fn new(
        address: super::SessionAddress,
        machine: impl Into<String>,
        parent: SessionId,
        cwd: PathBuf,
        updated_at: u64,
    ) -> Self {
        Self {
            address,
            machine: machine.into(),
            parent,
            cwd,
            title: None,
            state: None,
            updated_at,
            detached_since: None,
            job: None,
        }
    }

    /// It, heard of no more since `detached_since`, if the two machines
    /// were unlinked.
    #[must_use]
    pub fn detached_since(self, detached_since: Option<u64>) -> Self {
        Self {
            detached_since,
            ..self
        }
    }

    /// It, titled `title` and in `state`, as last heard.
    #[must_use]
    pub fn heard(self, title: Option<String>, state: Option<super::JobState>) -> Self {
        Self {
            title,
            state,
            ..self
        }
    }
}

/// One session, as [`SESSION_LIST_DETAILED`] reports it: its
/// [`SessionSummary`]'s fields, then the agent it runs as, the session that
/// started it, its mark, what runs it, and whether it was seen. Goes at the
/// next major with [`SESSION_LIST_DETAILED`].
///
/// On the wire it is a [`SessionSummary`] with more optional fields,
/// so folding them into it changes no row a client reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DetailedSessionSummary {
    #[serde(flatten)]
    pub summary: SessionSummary,
    /// The agent the session runs as, by id, as
    /// [`super::SessionNewParams::agent`] takes it: the one a `/agent:` first
    /// prompt rebound it to, if one did, and `default` for the default
    /// agent. Absent for a session saved before agents were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The session that started this one through session control, saved
    /// with the session: the one [`super::SessionNewParams::parent`] named,
    /// or, when that names a subagent's or workflow node's session, the
    /// session whose turn runs that subagent or workflow. Absent for a
    /// session nothing started that way, one whose `parent` no job of the
    /// daemon writes, and one started before the daemon saved it. The id
    /// alone names the parent, and a list may not hold it: the parent may be
    /// deleted, a fork, unsaved, in another workspace or on another page.
    /// A client treats a parent it cannot find as none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SessionId>,
    /// The session of another machine that started this one through
    /// session control, as its job keeps it
    /// ([`super::JobSummary::parent_address`]); `parent` is then absent.
    /// Absent for a session no job of the daemon runs.
    ///
    /// NEXT_MAJOR(rho-protocol): make DetailedSessionSummary::parent a SessionAddress and remove parent_address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_address: Option<super::SessionAddress>,
    /// The linked machine that started this one with no session of its
    /// own, as an outside agent's call there did, as its job keeps it
    /// ([`super::JobSummary::started_by_machine`]); `parent` and
    /// `parent_address` are then absent. Absent for a session no job of the
    /// daemon runs.
    ///
    /// NEXT_MAJOR(rho-protocol): name a listed session's starter with one field that is a session, a session address or a machine, and remove started_by_machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by_machine: Option<super::MachineStarter>,
    /// How the person has marked the session ([`super::SESSION_MARK`]);
    /// absent while it has no mark, and from a daemon that keeps none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<SessionMark>,
    /// Where the person put the session among the others, whatever its mark,
    /// the latest place on top. Absent while they never moved it: a list a
    /// person orders then puts it at [`super::Place::since`] it was pinned or
    /// [created](Self::created_at). A daemon that does not name
    /// [`super::DaemonFeature::SessionPlace`] has one for a pinned session
    /// alone, and one that does not name
    /// [`super::DaemonFeature::CustomOrder`] has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<super::Place>,
    /// Unix time, in seconds, when the session was created, which never
    /// changes. Absent from a daemon that does not name
    /// [`super::DaemonFeature::SessionPlace`].
    ///
    /// NEXT_MAJOR(rho-protocol): make DetailedSessionSummary::created_at required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<u64>,
    /// What runs the session's turns, for a sidebar's runtime chip: rho's
    /// own loop, or an agent of another runtime. Absent from a daemon that
    /// predates it, whose sessions all run on rho's own loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<super::AgentRuntime>,
    /// When the session's last turn ended and a person last saw it since,
    /// as its job says ([`super::JobSummary::seen`]); empty for a session no
    /// job of the daemon ran a turn of, and from a daemon that does not
    /// name [`super::DaemonFeature::SessionSeen`].
    #[serde(flatten)]
    pub seen: super::SessionSeen,
    /// The Discord channel this session answers in as the machine's bot, by
    /// id ([`super::BotChannel::id`]), also once another session has taken
    /// its place; absent for any other session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_channel: Option<String>,
}

impl DetailedSessionSummary {
    /// Builds it from each of its fields but [`Self::engine`], which
    /// [`Self::on_engine`] sets.
    pub fn new(
        summary: SessionSummary,
        agent: Option<String>,
        parent: Option<SessionId>,
        mark: Option<SessionMark>,
    ) -> Self {
        Self {
            summary,
            agent,
            parent,
            parent_address: None,
            started_by_machine: None,
            mark,
            place: None,
            created_at: None,
            engine: None,
            seen: super::SessionSeen::default(),
            bot_channel: None,
        }
    }

    /// It, put at `place` among the others ([`Self::place`]).
    #[must_use]
    pub fn with_place(self, place: Option<super::Place>) -> Self {
        Self { place, ..self }
    }

    /// It, created at `created_at` ([`Self::created_at`]).
    #[must_use]
    pub fn with_created_at(self, created_at: u64) -> Self {
        Self {
            created_at: Some(created_at),
            ..self
        }
    }

    /// It, answering in the Discord channel `channel`
    /// ([`Self::bot_channel`]).
    #[must_use]
    pub fn with_bot_channel(self, channel: Option<String>) -> Self {
        Self {
            bot_channel: channel,
            ..self
        }
    }

    /// It, started by `parent`, a session of another machine
    /// ([`Self::parent_address`]).
    #[must_use]
    pub fn with_parent_address(self, parent: Option<super::SessionAddress>) -> Self {
        Self {
            parent_address: parent,
            ..self
        }
    }

    /// It, started by `machine`, a linked machine with no session of its
    /// own in the call ([`Self::started_by_machine`]).
    #[must_use]
    pub fn with_started_by_machine(self, machine: Option<super::MachineStarter>) -> Self {
        Self {
            started_by_machine: machine,
            ..self
        }
    }

    /// It, run by `engine`.
    #[must_use]
    pub fn on_engine(self, engine: super::AgentRuntime) -> Self {
        Self {
            engine: Some(engine),
            ..self
        }
    }

    /// It, with what its job says of its last turn's end and when it was
    /// seen.
    #[must_use]
    pub fn with_seen(self, seen: super::SessionSeen) -> Self {
        Self { seen, ..self }
    }
}

/// Params of [`SESSION_SEARCH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSearchParams {
    /// Words a message must all hold, ignoring case and stemmed as the
    /// index stems them; the last also matches as a prefix, so results
    /// follow typing. Literal: no operators. Blank is
    /// [`crate::ErrorCode::InvalidParams`], and so is one over the daemon's
    /// limit, which the error names.
    pub query: String,
    /// Only the sessions saved in this workspace, as
    /// [`SessionListParams::cwd`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The [`SessionSearchResponse::next_cursor`] of the page before;
    /// absent for the first page. A cursor the daemon did not issue is
    /// [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Sessions per page: 20 when absent, and at most the daemon's limit,
    /// 100, which the error refusing a larger one names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<NonZeroU32>,
}

impl SessionSearchParams {
    /// Builds it from each of its fields.
    pub fn new(
        query: impl Into<String>,
        cwd: Option<PathBuf>,
        cursor: Option<String>,
        limit: Option<NonZeroU32>,
    ) -> Self {
        Self {
            query: query.into(),
            cwd,
            cursor,
            limit,
        }
    }
}

/// Result of [`SESSION_SEARCH`]: the matching sessions, newest
/// `updated_at` first, the more relevant first among those saved in the
/// same second. Following `next_cursor` pages as [`SESSION_LIST`] does: a
/// session saved during the walk moves ahead of the cursor and is missed.
/// Relevance moves as the index changes, so a session saved in the same
/// second as the last one a page returned may be repeated or missed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSearchResponse {
    pub sessions: Vec<SessionSearchHit>,
    /// The cursor of the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// How many sessions match in all.
    pub total: u64,
    /// The index has not read every transcript yet (first use, after its
    /// schema changed, or for a few searches while one whose read failed
    /// or that changed as it was read waits to be read again), so this
    /// page may miss matches. Search again later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub indexing: bool,
}

impl SessionSearchResponse {
    /// Builds it from each of its fields.
    pub fn new(
        sessions: Vec<SessionSearchHit>,
        next_cursor: Option<String>,
        total: u64,
        indexing: bool,
    ) -> Self {
        Self {
            sessions,
            next_cursor,
            total,
            indexing,
        }
    }
}

/// One session [`SESSION_SEARCH`] found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionSearchHit {
    /// The session as [`SESSION_LIST_DETAILED`] shows it, so a client
    /// needn't have listed it.
    pub session: DetailedSessionSummary,
    /// How many of its messages match.
    pub matching_messages: u64,
    /// Its best one or two matching messages, best first.
    pub excerpts: Vec<SearchExcerpt>,
}

impl SessionSearchHit {
    /// Builds it from each of its fields.
    pub fn new(
        session: DetailedSessionSummary,
        matching_messages: u64,
        excerpts: Vec<SearchExcerpt>,
    ) -> Self {
        Self {
            session,
            matching_messages,
            excerpts,
        }
    }
}

/// A message [`SESSION_SEARCH`] matched, around its first match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SearchExcerpt {
    pub role: ExcerptRole,
    /// At most ~320 characters of the message, around its first match.
    pub text: String,
    /// The matched words in `text`, as byte ranges on char boundaries, in
    /// order (FTS5 `highlight()`).
    pub highlights: Vec<Range<u32>>,
    /// Where an attach's replay shows the message, by the id it gives it;
    /// absent when no replayed event shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<SearchLocation>,
    /// When the message was saved, unix seconds (the clock of
    /// [`SessionSummary::updated_at`]); absent when its time doesn't read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<u64>,
}

impl SearchExcerpt {
    /// Builds it from each of its fields.
    pub fn new(
        role: ExcerptRole,
        text: impl Into<String>,
        highlights: Vec<Range<u32>>,
        at: Option<SearchLocation>,
        saved_at: Option<u64>,
    ) -> Self {
        Self {
            role,
            text: text.into(),
            highlights,
            at,
            saved_at,
        }
    }
}

/// Who wrote a [`SearchExcerpt`]'s message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExcerptRole {
    /// The person, or a host input a replay shows as theirs.
    User,
    /// The agent: its text and the tool calls it wrote.
    Agent,
    /// A tool's output.
    ToolResult,
    /// A tool's output when the call failed.
    ToolError,
    /// A role a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// The replayed event that shows a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SearchLocation {
    /// A user or agent message: the [`MessageId`] its replay's first event
    /// carries, which its live events carried when a turn streamed it.
    Message { id: MessageId },
    /// A tool result, or an agent message that only calls tools: the
    /// [`ToolCallId`] of the call replay opens for it.
    ToolCall { id: ToolCallId },
    /// A location a newer daemon sends that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`SESSION_RENAME`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRenameParams {
    pub session: SessionId,
    /// The new title, surrounding whitespace trimmed. One that is empty,
    /// holds a control character such as a newline, or runs over the
    /// daemon's 500 characters is refused as
    /// [`crate::ErrorCode::InvalidParams`], naming why.
    pub title: String,
}

/// Result of [`SESSION_RENAME`]: the title is saved, and clients attached
/// to the session receive it as [`super::SessionEvent::TitleChanged`]. A
/// generated title never replaces it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionRenameResponse {}

/// Params of [`SESSION_DELETE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDeleteParams {
    pub session: SessionId,
    /// Refuse a session a client is attached to, as
    /// [`crate::ErrorCode::SessionInUse`], rather than detach its clients:
    /// for a client that deletes sessions it is not showing and cannot
    /// tell which of them another client has open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unless_attached: bool,
    /// What the delete does with the session's turn under way and its
    /// background work. Omitted is [`DeleteWork::Refuse`]; a daemon from
    /// before this field ignores it and refuses.
    #[serde(default, skip_serializing_if = "refuses")]
    pub work: DeleteWork,
}

/// What [`SESSION_DELETE`] does with a session's work: its turn under way,
/// whichever client started it, and its background work, the processes,
/// workflow runs and subagents its turns started and the results of
/// finished work no turn took yet. The loaded sessions it owns, its forks
/// and its subagents' sessions a person reopened, deleted with it, are
/// treated the same. The daemon reads it, so it has no `Unknown`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeleteWork {
    /// Refuse the delete as [`crate::ErrorCode::SessionBusy`] while there is
    /// any.
    #[default]
    Refuse,
    /// Stop the work, as an ACP v2 host's `session/delete` requires: hold
    /// the session's results ([`super::SESSION_BACKGROUND_HOLD`]), cancel
    /// its turn and wait for it to end, then delete, which ends the
    /// background work and drops the results with the session.
    Stop,
}

/// Whether the delete refuses a session with work, the default the wire
/// leaves out.
fn refuses(work: &DeleteWork) -> bool {
    *work == DeleteWork::Refuse
}

/// Result of [`SESSION_DELETE`]: the session's files are gone, with those
/// of the sessions it owns, its subagents' and forks',
/// and the daemon has unloaded it, detaching its clients as
/// [`super::DetachReason::Deleted`]. Their jobs leave [`super::JOB_LIST`],
/// which a client that follows it hears as [`super::JobChangedParams::removed`].
/// The sessions it started through session control
/// ([`super::SessionNewParams::parent`]) stay, still naming it as
/// [`DetailedSessionSummary::parent`].
///
/// A session whose turn is under way, a settings change waiting or
/// applying, background work running, such as a subagent, or a run it started not yet
/// finished is refused as [`crate::ErrorCode::SessionBusy`], its turn and
/// its background work only under [`DeleteWork::Refuse`]; one another
/// process has open, or one a session it started is open in, as
/// [`crate::ErrorCode::SessionInUse`]. Either refusal leaves a loaded
/// session loaded. A session the daemon loaded but that has saved nothing
/// yet is unloaded all the same. An id the daemon has not loaded and nothing
/// is saved under is [`crate::ErrorCode::SessionNotFound`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDeleteResponse {}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
