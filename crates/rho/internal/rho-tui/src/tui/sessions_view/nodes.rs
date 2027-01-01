//! Joins what the daemon says of a session in three places into one entry:
//! the saved sessions, the jobs, which say what each is doing now, and the
//! pull requests. Pure.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use rho_protocol::{
    DetailedSessionSummary, InputRequest, JobId, JobKind, JobState, JobSummary, PromptedBy,
    PullRequestSummary, SessionId, SessionPullRequests,
};

use super::Scope;
use crate::tui::{
    agent_rail::ChildTarget,
    daemon_job::{self, child_run, waits_on, ChildAgent, Waits},
    pull_request_set::{found_in_repos, is_open, name_in},
    session_states::{is_child, newest_jobs, state_of, SessionState},
};
use rho_bot::asked_by_bot;

/// What the daemon last said, before it is joined.
pub(super) struct Sources<'a> {
    pub(super) scope: &'a Scope,
    /// Oldest first, as the daemon lists them.
    pub(super) jobs: &'a [JobSummary],
    /// Newest first, as the daemon lists them.
    pub(super) saved: &'a [DetailedSessionSummary],
    pub(super) pull_requests: &'a HashMap<SessionId, SessionPullRequests>,
    /// The session this TUI follows, which the person is looking at.
    pub(super) followed: Option<&'a SessionId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Talk {
    Chat,
    Channel,
}

/// One session, or a run one of them started.
#[derive(Clone, Debug)]
pub(super) struct Node {
    /// The session's id, or a run's job id.
    pub(super) key: String,
    /// The session itself; `None` for a run.
    pub(super) session: Option<SessionId>,
    /// Only the session the bot record names, never a previous one in the same folder.
    pub(super) talk: Option<Talk>,
    /// What Enter opens; `None` for a run of no session the daemon knows.
    pub(super) opens: Option<ChildTarget>,
    /// The key of the entry that started it, when that is listed.
    pub(super) parent: Option<String>,
    pub(super) title: String,
    /// The project's folder, which for a worktree is where it was added
    /// from, and the folder's name.
    pub(super) project_path: PathBuf,
    pub(super) project: String,
    /// Where it works.
    pub(super) path: PathBuf,
    pub(super) state: SessionState,
    /// Whether this TUI follows it.
    pub(super) here: bool,
    /// Whether a turn is under way, which can be stopped.
    pub(super) in_progress: bool,
    /// Unix seconds of what the row's time counts from; 0 when unknown.
    pub(super) since: u64,
    /// How long the turn under way has run.
    pub(super) turn: Option<Duration>,
    pub(super) pull_request: Option<NamedPullRequest>,
    /// The oldest request the person can answer, and the session it is
    /// answered on.
    pub(super) ask: Option<(SessionId, InputRequest)>,
    /// How many things on its surfaces wait for the person.
    pub(super) waiting: Option<u32>,
    /// Why its last turn failed, when it did, seen or not.
    pub(super) failure: Option<String>,
    /// The branch, agent, model and cost, those that are known.
    pub(super) facts: Vec<String>,
    pub(super) prompt: Option<String>,
    /// What the filter matches, in lowercase.
    pub(super) search: String,
}

impl Node {
    /// Whether it is renamed, stopped, written to and deleted from the list.
    pub(super) fn is_managed(&self) -> bool {
        self.session.is_some() && self.talk.is_none()
    }

    /// Whether it asks something that has to be answered first, unlike what
    /// waits on its surfaces.
    pub(super) fn asks(&self) -> bool {
        // An earlier daemon does not say what it asks.
        self.ask.is_some() || (self.state == SessionState::NeedsYou && self.waiting.is_none())
    }

    /// Its pull request as `#12`, or nothing.
    pub(super) fn pull_request_number(&self) -> String {
        self.pull_request
            .as_ref()
            .map(|named| format!("#{}", named.summary.id.number))
            .unwrap_or_default()
    }
}

/// The jobs by what names them.
struct Jobs<'a> {
    by_id: HashMap<&'a JobId, &'a JobSummary>,
    /// The latest job of each session, whose state is the session's.
    by_session: HashMap<&'a SessionId, &'a JobSummary>,
}

impl<'a> Jobs<'a> {
    fn of(jobs: &'a [JobSummary]) -> Self {
        Self {
            by_id: jobs.iter().map(|job| (&job.id, job)).collect(),
            by_session: newest_jobs(jobs).collect(),
        }
    }

    /// The session `job` runs in: its own, or for a run, the one whose turn
    /// started it.
    fn session_of(&self, mut job: &'a JobSummary) -> Option<&'a SessionId> {
        // Each step goes up one job, so a chain is never longer than the
        // list.
        for _ in 0..self.by_id.len() {
            if job.kind == JobKind::Session {
                return job.session.as_ref();
            }
            job = self.by_id.get(job.parent.as_ref()?)?;
        }
        None
    }
}

/// Every session, saved or loaded, and the runs under way.
pub(super) fn nodes(sources: &Sources<'_>) -> Vec<Node> {
    let jobs = Jobs::of(sources.jobs);
    let mut nodes = Vec::new();
    let mut folders = HashSet::new();
    let mut listed = HashSet::new();
    for saved in sources.saved {
        let session = &saved.summary.session;
        if !listed.insert(session) {
            continue;
        }
        let newest_in_folder = folders.insert(saved.summary.cwd.as_path());
        let pull_request = sources
            .pull_requests
            .get(session)
            .and_then(|set| named_pull_request(set, newest_in_folder));
        let job = jobs.by_session.get(session).copied();
        nodes.push(node(sources, &jobs, Entry::Saved(saved, job), pull_request));
    }
    for job in sources.jobs {
        // Its starter reads how a run ended; only one under way is listed.
        // A session that saved nothing yet, or that the saved list leaves
        // out, as `rho run`'s, is listed while the daemon has it loaded.
        let shows = match (&job.kind, &job.session) {
            (JobKind::Session, Some(session)) => {
                (job.live.is_some() || job.state.in_progress())
                    && jobs
                        .by_session
                        .get(session)
                        .is_some_and(|last| last.id == job.id)
                    && listed.insert(session)
            }
            _ => job.state.in_progress(),
        };
        if shows {
            nodes.push(node(sources, &jobs, Entry::Job(job), None));
        }
    }
    nodes.retain(|node| sources.scope.holds(node));
    let keys: HashSet<String> = nodes.iter().map(|node| node.key.clone()).collect();
    let chats: HashMap<_, _> = nodes
        .iter()
        .filter(|node| node.talk == Some(Talk::Chat))
        .map(|node| (node.path.clone(), node.key.clone()))
        .collect();
    for node in &mut nodes {
        // A channel's workspace is directly below its bot's private workspace.
        // A bot can have a channel before anyone opens a private chat with it.
        if let Some(talk) = node.talk {
            node.parent = match talk {
                Talk::Chat => None,
                Talk::Channel => node.path.parent().and_then(|path| chats.get(path)).cloned(),
            };
            continue;
        }
        // A starter that is not listed, such as a deleted one, is none.
        node.parent = node
            .parent
            .take()
            .filter(|parent| *parent != node.key && keys.contains(parent));
    }
    nodes
}

/// What an entry is read from.
#[derive(Clone, Copy)]
enum Entry<'a> {
    /// A saved session, and its job once the daemon ran one.
    Saved(&'a DetailedSessionSummary, Option<&'a JobSummary>),
    /// A session not listed as saved, or a run.
    Job(&'a JobSummary),
}

fn node(
    sources: &Sources<'_>,
    jobs: &Jobs<'_>,
    entry: Entry<'_>,
    pull_request: Option<NamedPullRequest>,
) -> Node {
    let (saved, job) = match entry {
        Entry::Saved(saved, job) => (Some(saved), job),
        Entry::Job(job) => (None, Some(job)),
    };
    let of_session = |session: &SessionId| {
        let opens = ChildTarget::Session(session.clone());
        (Some(session.clone()), session.to_string(), Some(opens))
    };
    let (session, key, opens) = match entry {
        Entry::Saved(saved, _) => of_session(&saved.summary.session),
        Entry::Job(job) => match &job.session {
            Some(session) if job.kind == JobKind::Session => of_session(session),
            _ => {
                let opens = child_run(job)
                    .map(ChildTarget::Run)
                    .or_else(|| jobs.session_of(job).cloned().map(ChildTarget::Session));
                (None, job.id.as_str().to_owned(), opens)
            }
        },
    };
    let parent = job
        .and_then(|job| job.parent.as_ref())
        .and_then(|parent| jobs.by_id.get(parent))
        .map(|parent| match (&parent.kind, &parent.session) {
            (JobKind::Session, Some(session)) => session.to_string(),
            _ => parent.id.as_str().to_owned(),
        })
        .or_else(|| Some(saved?.parent.as_ref()?.to_string()));
    let child = job.is_some_and(is_child) || saved.is_some_and(|saved| saved.parent.is_some());
    let here = session.is_some() && session.as_ref() == sources.followed;
    // The person looks at the one they follow, and a child reports to its
    // starter.
    let ends_are_news = !here && !child;
    let state = state(job, saved, pull_request.as_ref(), ends_are_news);
    let live = job.and_then(|job| job.live.as_ref());
    let path = saved
        .map(|saved| saved.summary.cwd.clone())
        .or_else(|| job.map(|job| job.workspace.clone()))
        .unwrap_or_default();
    let talk = session
        .as_ref()
        .and_then(|session| rho_bot::saved_talk(session.as_str(), &path));

    let project = job.map_or(path.as_path(), JobSummary::project);
    let updated = saved.map_or(0, |saved| saved.summary.updated_at);
    let since = match job {
        Some(job) if job.state.in_progress() => job.updated_at,
        Some(job) => job
            .seen
            .turn_ended_at_ms
            .map_or(updated.max(job.updated_at), |ended| ended / 1000),
        None => updated,
    };
    let mut node = Node {
        here,
        in_progress: job.is_some_and(|job| job.state.in_progress()),
        talk: talk.as_ref().map(|talk| {
            if talk.channel.is_some() {
                Talk::Channel
            } else {
                Talk::Chat
            }
        }),
        title: talk.map_or_else(
            || title(job, saved),
            |talk| talk.channel.unwrap_or(talk.bot),
        ),
        project: rho_other_agents::paths::dir_name(project),
        project_path: project.to_path_buf(),
        state,
        since,
        turn: live
            .and_then(|live| live.turn_elapsed_ms)
            .map(Duration::from_millis),
        pull_request,
        ask: job.and_then(|job| {
            let request = job
                .live
                .as_ref()?
                .inputs
                .iter()
                .filter(|request| request.for_person())
                // What the bot asks can wait for days, and a turn can't.
                .min_by_key(|request| asked_by_bot(&request.ask).is_some())?;
            Some((job.session.clone()?, request.clone()))
        }),
        waiting: job.and_then(|job| Some(job.waiting?.count)),
        failure: job
            .filter(|job| matches!(job.state, JobState::Failed | JobState::TimedOut))
            .map(|job| job.error.clone().unwrap_or_else(|| "failed".to_owned())),
        facts: job.map(facts).unwrap_or_default(),
        prompt: saved.and_then(|saved| saved.summary.last_user_message.clone()),
        search: String::new(),
        key,
        session,
        opens,
        parent,
        path,
    };
    node.search = search_text(&node, saved);
    node
}

fn state(
    job: Option<&JobSummary>,
    saved: Option<&DetailedSessionSummary>,
    pull_request: Option<&NamedPullRequest>,
    ends_are_news: bool,
) -> SessionState {
    let state = match (job, saved) {
        (Some(job), _) => state_of(job, ends_are_news),
        (None, Some(saved)) if ends_are_news && saved.seen.ended_unseen() => SessionState::Done,
        (None, _) => SessionState::None,
    };
    // Between turns the session waits on its pull request, and a turn that
    // rho started for news of it is not for the person to read.
    let own_turn = job.is_some_and(|job| job.prompted_by == Some(PromptedBy::Person));
    let between = state == SessionState::None || (state == SessionState::Done && !own_turn);
    if between && pull_request.is_some_and(|named| named.watched && is_open(&named.summary)) {
        SessionState::Watching
    } else {
        state
    }
}

/// What names it: its title, the newest first, else its first message.
fn title(job: Option<&JobSummary>, saved: Option<&DetailedSessionSummary>) -> String {
    let filled = |title: Option<&String>| title.filter(|title| !title.trim().is_empty()).cloned();
    let live = job.and_then(|job| job.live.as_ref());
    let title = filled(live.and_then(|live| live.title.as_ref()))
        .or_else(|| filled(saved.and_then(|saved| saved.summary.title.as_ref())))
        // As plain text: the message may be Markdown.
        .or_else(|| rho_sessions::title::placeholder(saved?.summary.first_user_message.as_deref()?))
        .or_else(|| job.map(daemon_job::title))
        .unwrap_or_else(|| "New session".to_owned());
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn facts(job: &JobSummary) -> Vec<String> {
    let mut facts: Vec<String> = Vec::new();
    if let Some(place) = job.queue {
        facts.push(format!("{} in line", place.position));
    }
    if waits_on(job) == Some(Waits::Session) {
        facts.push("asks a session".to_owned());
    }
    if let Some(worktree) = &job.worktree {
        facts.push(worktree.branch.clone());
    }
    if job.worktree_stale {
        facts.push("stale worktree".to_owned());
    }
    let agent = job.child.as_ref().and_then(ChildAgent::of);
    facts.extend(agent.as_ref().and_then(ChildAgent::label));
    if let Some(live) = &job.live {
        facts.push(live.model.model.clone());
        if let Some(cost) = live.usage.and_then(|usage| usage.cost_usd_micros) {
            facts.push(rho_sessions::presentation::number::format_usd(cost));
        }
    }
    facts
}

fn search_text(node: &Node, saved: Option<&DetailedSessionSummary>) -> String {
    // A child, or one seen since, reads as at rest, and its pane says why.
    let failure = node.failure.as_deref();
    let first = saved.and_then(|saved| saved.summary.first_user_message.as_deref());
    [
        node.title.as_str(),
        &node.key,
        &node.project,
        node.state.label(),
        &node.path.to_string_lossy(),
    ]
    .into_iter()
    .chain(node.pull_request.iter().map(|named| named.name.as_str()))
    .chain(node.facts.iter().map(String::as_str))
    .chain(failure.map(|_| SessionState::Failed.label()))
    .chain(failure)
    .chain(first)
    .chain(node.prompt.as_deref())
    .collect::<Vec<_>>()
    .join("\n")
    .to_lowercase()
}

/// The pull request a row names, and whether the session's agent watches it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NamedPullRequest {
    pub(super) summary: PullRequestSummary,
    /// What names it where there is room, as `#12` or `parcel #12`.
    pub(super) name: String,
    watched: bool,
}

/// The pull request `set` is named by: an open one linked to the session
/// before a merged one. The branch's, and that of a repository the folder
/// holds, is every session's in that folder, so only the newest of them names
/// it.
fn named_pull_request(
    set: &SessionPullRequests,
    newest_in_folder: bool,
) -> Option<NamedPullRequest> {
    let linked = set
        .linked
        .iter()
        .filter_map(|linked| Some((linked.summary.as_ref()?, linked.watched)));
    let of_repos = found_in_repos(set).map(|(_, _, summary)| summary);
    let checked_out = set.branch_pull_request().into_iter().chain(of_repos);
    let checked_out = checked_out
        .filter(|_| newest_in_folder)
        .map(|summary| (summary, /*watched*/ false));
    let all: Vec<_> = linked.chain(checked_out).collect();
    let open = all.iter().find(|(summary, _)| is_open(summary));
    let &(summary, watched) = open.or(all.first())?;
    Some(NamedPullRequest {
        name: name_in(set, &summary.id),
        summary: summary.clone(),
        watched,
    })
}

#[cfg(test)]
#[path = "nodes_tests.rs"]
pub(super) mod tests;
