//! `/jobs`: every job the daemon runs, across projects, in one list, with
//! the keys to act on the selected one (#1668).
//!
//! The list is `rho/job/list`, which the daemon rail already polls; the
//! view takes each answer while it is open. A row's keys send their
//! requests on the followed session's connection and go on without
//! waiting; a request the daemon refuses shows as the view's notice. A
//! request another session waits on is answered by that session's id, with
//! no attachment to it, so the view answers prompts in any project.
//! Attaching switches the session this TUI follows, and moves the TUI to
//! that session's workspace (`daemon_switch`).

use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::Modifier,
    text::{Line, Span},
};
use rho_protocol::{
    methods::{SessionAnswer, SessionCancel, SessionNew, SessionPrompt, SessionSteer},
    Ask, ClientEnvironment, ContentBlock, ErrorCode, InputAnswer, InputRequest, JobId, JobKind,
    JobState, JobSummary, PromptAuthor, SessionAnswerParams, SessionCancelParams, SessionId,
    SessionNewParams, SessionPart, SessionPromptParams, SessionSteerParams,
};

use super::{
    agent_rail::{ChildTarget, SubagentAttachTarget},
    approval::ApprovalPrompt,
    daemon_job::{child_run, waits_on, ChildAgent, Waits},
    daemon_launch::DaemonLaunch,
    overlay_panel::{reveal_panel_cursor, terminal_area, PanelBody, PanelKeyOutcome, PanelState},
    panel_text::indented_wrapped_lines,
    render::{truncate_keep_end, truncate_one_line},
    session_attach::AttachPhase,
    App, ComposerMode, DefaultTerminal, PanelOverlay, Theme,
};
use crate::app::daemon_client::{Daemon, DaemonError};

mod hints;
mod read;
mod rows;

use hints::Hint;
use read::UnfollowedRead;
use rows::{groups, Group, Row, Status};

/// The daemon's jobs, as far as this TUI could read them.
enum Listing {
    /// Before the first answer.
    Loading,
    Listed(Vec<JobSummary>),
    /// Why the last read failed. What it listed before may have changed
    /// since, so none of it shows.
    Unreadable(String),
}

impl Listing {
    fn jobs(&self) -> &[JobSummary] {
        match self {
            Self::Listed(jobs) => jobs,
            Self::Loading | Self::Unreadable(_) => &[],
        }
    }
}

/// A session being started, as typed.
#[derive(Debug)]
struct NewSession {
    /// The directory it works in.
    path: String,
    /// Whether it works in a git worktree of its own there (#1673), which
    /// Tab toggles.
    worktree: bool,
    /// Its first prompt.
    prompt: String,
}

/// What the view's keys go to.
#[derive(Debug)]
enum Mode {
    /// The list: keys select a row and act on it.
    Browse,
    /// Typing the filter, which applies as it is typed.
    Filter,
    /// Typing a message for session `session`, which steers its turn when
    /// one is under way as the message is sent, and starts its next when
    /// none is.
    Message { session: SessionId, text: String },
    /// Typing the directory a new session works in.
    NewWorkspace(NewSession),
    /// Typing the new session's first prompt.
    NewPrompt(NewSession),
}

/// The `/jobs` overlay.
pub(super) struct JobsView {
    daemon: Arc<Daemon>,
    /// The session this TUI follows, whose job the view opens on; none
    /// before its first prompt opened it.
    followed: Option<SessionId>,
    /// What this TUI opens its sessions with. A session started here opens
    /// with its setup, though always saved, and in the followed session's
    /// workspace as the launch's agent too, so attaching finds the agent
    /// the launch named; following a session there already checked that
    /// agent. Another workspace may not define it, so a session there runs
    /// as its default.
    launch: DaemonLaunch,
    jobs: Listing,
    unfollowed: UnfollowedRead,
    selected: Option<JobId>,
    filter: String,
    mode: Mode,
    /// Why the last request failed, until the next key.
    notice: Arc<Mutex<Option<String>>>,
    /// The messages left unsent, with Esc or because the daemon refused
    /// them, by the session each was for, which `m` on that session takes
    /// up again.
    drafts: Arc<Mutex<HashMap<SessionId, String>>>,
    /// The new sessions left unstarted, with Esc once they had a prompt or
    /// because the start failed before the prompt was sent; `n` takes up
    /// the last again.
    new_drafts: Arc<Mutex<Vec<NewSession>>>,
    /// The session whose turn the last key, `c`, asked to cancel, which a
    /// second `c` confirms.
    cancel_armed: Option<SessionId>,
    /// The child closing the view attaches: a session to follow, or a
    /// subagent's run to open read-only in place, as `rho attach` follows a
    /// run without taking it over.
    attach: Option<ChildTarget>,
    panel: PanelState,
}

impl std::fmt::Debug for JobsView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("JobsView")
            .field("selected", &self.selected)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl JobsView {
    fn new(daemon: Arc<Daemon>, followed: Option<SessionId>, launch: DaemonLaunch) -> Self {
        Self {
            daemon,
            followed,
            launch,
            jobs: Listing::Loading,
            unfollowed: UnfollowedRead::default(),
            selected: None,
            filter: String::new(),
            mode: Mode::Browse,
            notice: Arc::default(),
            drafts: Arc::default(),
            new_drafts: Arc::default(),
            cancel_armed: None,
            attach: None,
            panel: PanelState::default(),
        }
    }

    fn groups(&self) -> Vec<Group> {
        groups(self.jobs.jobs(), &self.filter)
    }

    fn job(&self, id: &JobId) -> Option<&JobSummary> {
        self.jobs.jobs().iter().find(|job| &job.id == id)
    }

    fn selected_job(&self) -> Option<&JobSummary> {
        self.job(self.selected.as_ref()?)
    }

    /// Takes the daemon's latest list, keeping the selection on its job
    /// while that is listed. With no selection yet, it selects the followed
    /// session's job. Returns whether the selection's rows may have moved or
    /// grown, so the view scrolls to them again.
    fn show(&mut self, jobs: Vec<JobSummary>) -> bool {
        let before = self.cursor_place();
        if self.selected.is_none() {
            self.selected = jobs
                .iter()
                .find(|job| job.session.is_some() && job.session == self.followed)
                .map(|job| job.id.clone());
        }
        self.jobs = Listing::Listed(jobs);
        self.select_listed();
        before != self.cursor_place()
    }

    /// Where the selection is in the list, how many rows down to it say why
    /// their job failed, and whether its job asks something: the last two
    /// show under their rows.
    fn cursor_place(&self) -> (Option<usize>, usize, bool) {
        let rows: Vec<Row> = self
            .groups()
            .into_iter()
            .flat_map(|group| group.rows)
            .collect();
        let at = self
            .selected
            .as_ref()
            .and_then(|selected| rows.iter().position(|row| &row.job == selected));
        let reasons = rows
            .iter()
            .take(at.map_or(0, |at| at + 1))
            .filter(|row| row.reason.is_some())
            .count();
        (at, reasons, self.open_request().is_some())
    }

    /// Moves the selection to a listed row when it names none.
    fn select_listed(&mut self) {
        let listed: Vec<JobId> = self.listed();
        if !self
            .selected
            .as_ref()
            .is_some_and(|selected| listed.contains(selected))
        {
            self.selected = listed.into_iter().next();
        }
    }

    /// The listed jobs, in row order.
    fn listed(&self) -> Vec<JobId> {
        self.groups()
            .into_iter()
            .flat_map(|group| group.rows)
            .map(|row| row.job)
            .collect()
    }

    /// Moves the selection `by` rows, stopping at either end.
    fn step(&mut self, by: isize) {
        let listed = self.listed();
        let at = self
            .selected
            .as_ref()
            .and_then(|selected| listed.iter().position(|job| job == selected));
        let next = match at {
            Some(at) => at
                .saturating_add_signed(by)
                .min(listed.len().saturating_sub(1)),
            None => 0,
        };
        self.selected = listed.into_iter().nth(next);
    }

    /// Selects the next job after the selection that needs input, wrapping.
    fn jump_to_needs_input(&mut self) {
        let listed = self.listed();
        let start = self
            .selected
            .as_ref()
            .and_then(|selected| listed.iter().position(|job| job == selected))
            .map_or(0, |at| at + 1);
        let next = (0..listed.len())
            .map(|offset| &listed[(start + offset) % listed.len()])
            .find(|id| self.job(id).and_then(waits_on) == Some(Waits::Person));
        match next {
            Some(next) => self.selected = Some(next.clone()),
            None => self.say("no job needs input"),
        }
    }

    fn say(&self, notice: impl Into<String>) {
        *lock(&self.notice) = Some(notice.into());
    }

    fn notice(&self) -> Option<String> {
        lock(&self.notice).clone()
    }

    /// Sends `request` without waiting; a refusal becomes the notice
    /// `could not <what>: <why>`.
    fn send<F, E>(&self, what: &'static str, request: impl FnOnce(Arc<Daemon>) -> F)
    where
        F: std::future::Future<Output = Result<(), E>> + Send + 'static,
        E: std::fmt::Display,
    {
        let notice = Arc::clone(&self.notice);
        let request = request(Arc::clone(&self.daemon));
        tokio::spawn(async move {
            if let Err(error) = request.await {
                *lock(&notice) = Some(format!("could not {what}: {error}"));
            }
        });
    }

    /// The selected job's oldest open request, with the session it is
    /// answered on.
    fn open_request(&self) -> Option<(&SessionId, &InputRequest)> {
        let job = self.selected_job()?;
        let request = job.live.as_ref()?.inputs.first()?;
        Some((job.session.as_ref()?, request))
    }

    /// Answers the selected job's open approval with `answer`.
    fn answer(&self, answer: InputAnswer) {
        let Some((session, request)) = self.open_request() else {
            return;
        };
        let params = SessionAnswerParams {
            session: session.clone(),
            request: request.id,
            answer,
        };
        self.send("answer the request", |daemon| async move {
            daemon.request::<SessionAnswer>(&params).await.map(|_| ())
        });
    }

    /// The subagent run the selected job follows, which attaching opens
    /// read-only, as the agent rail and `/attach` do.
    fn selected_run(&self) -> Option<SubagentAttachTarget> {
        self.selected_job().and_then(child_run)
    }

    /// The session a message, a cancel, or an attach for the selected job
    /// goes to: the job's own, or for a run, the session that started it.
    /// Enter opens a subagent's run itself (see `selected_run`).
    fn session_of_selected(&self) -> Option<&SessionId> {
        let jobs = self.jobs.jobs();
        let mut job = self.selected_job()?;
        // Each step goes up one job, so a chain is never longer than the
        // list.
        for _ in 0..jobs.len() {
            if job.kind == JobKind::Session {
                return job.session.as_ref();
            }
            let parent = job.parent.as_ref()?;
            job = jobs.iter().find(|job| &job.id == parent)?;
        }
        None
    }

    /// The project the selected job lists under, as `rows::groups` groups
    /// it: a run nested under a session in a worktree lists under that
    /// session's project, not the worktree it runs in.
    fn selected_project(&self) -> Option<PathBuf> {
        let selected = self.selected.as_ref()?;
        self.groups()
            .into_iter()
            .find(|group| group.rows.iter().any(|row| &row.job == selected))
            .map(|group| group.workspace)
    }

    /// Cancels the turn of the selected job's session, at the second `c`
    /// in a row on it: `c` copies in every other panel, and a cancelled
    /// turn does not come back.
    fn cancel(&mut self) {
        if self.selected_job().is_none() {
            return;
        }
        let Some(session) = self.session_of_selected() else {
            return self.say("could not cancel job: no session of the daemon's started it");
        };
        let session = session.clone();
        if self.cancel_armed.take().as_ref() != Some(&session) {
            self.say("c again cancels this session's turn");
            self.cancel_armed = Some(session);
            return;
        }
        let params = SessionCancelParams { session };
        self.send("cancel the turn", |daemon| async move {
            daemon.request::<SessionCancel>(&params).await.map(|_| ())
        });
    }

    fn begin_message(&mut self) {
        if self.selected_job().is_none() {
            return;
        }
        let Some(session) = self.session_of_selected() else {
            return self.say("could not message job: no session of the daemon's started it");
        };
        let session = session.clone();
        if self.waits_on_request(&session) {
            return self.say("could not message job: it waits on a request; answer it first");
        }
        let text = lock(&self.drafts).remove(&session).unwrap_or_default();
        self.mode = Mode::Message { session, text };
    }

    /// Whether `session`'s turn waits on a request of its own, as last
    /// listed.
    fn waits_on_request(&self, session: &SessionId) -> bool {
        self.jobs.jobs().iter().any(|job| {
            job.kind == JobKind::Session
                && job.session.as_ref() == Some(session)
                && job.state == JobState::WaitingForInput
        })
    }

    /// Whether `session`'s job has a turn under way, as last listed.
    fn turn_under_way(&self, session: &SessionId) -> bool {
        self.jobs.jobs().iter().any(|job| {
            job.kind == JobKind::Session
                && job.session.as_ref() == Some(session)
                && job.state.in_progress()
        })
    }

    fn begin_new_session(&mut self) {
        let workspace = self
            .selected_project()
            .unwrap_or_else(|| self.launch.cwd.clone());
        let draft = lock(&self.new_drafts).pop();
        self.mode = Mode::NewWorkspace(draft.unwrap_or_else(|| NewSession {
            path: workspace.to_string_lossy().into_owned(),
            worktree: false,
            prompt: String::new(),
        }));
    }

    /// Runs the input a mode held once Enter confirmed it.
    fn confirm(&mut self) {
        match std::mem::replace(&mut self.mode, Mode::Browse) {
            Mode::Browse | Mode::Filter => {}
            Mode::Message { text, .. } if text.trim().is_empty() => {}
            // A turn waiting on a request takes neither a steer nor a
            // prompt: the draft stays, and Esc keeps it for the next `m`
            // once the request is answered from the list.
            Mode::Message { session, text } if self.waits_on_request(&session) => {
                self.mode = Mode::Message { session, text };
                self.say(
                    "could not send the message: the session waits on a request; \
                     Esc keeps this draft while you answer it",
                );
            }
            Mode::Message { session, text } => {
                // A message the daemon refuses comes back as the draft.
                let under_way = self.turn_under_way(&session);
                let drafts = Arc::clone(&self.drafts);
                self.send("send the message", move |daemon| async move {
                    let sent = message(daemon, session.clone(), text.clone(), under_way).await;
                    if sent.is_err() {
                        lock(&drafts).insert(session, text);
                    }
                    sent
                });
            }
            Mode::NewWorkspace(new) => {
                if Path::new(new.path.trim()).is_absolute() {
                    self.mode = Mode::NewPrompt(new);
                } else {
                    // Kept, so the path is fixed rather than typed again.
                    self.mode = Mode::NewWorkspace(new);
                    self.say("could not start session: the workspace must be an absolute path");
                }
            }
            Mode::NewPrompt(new) if new.prompt.trim().is_empty() => {}
            Mode::NewPrompt(new) => {
                let workspace = PathBuf::from(new.path.trim());
                let mut setup = self.launch.setup.clone();
                // Saved even under `--no-save`: no client follows it, so
                // one kept in memory alone is discarded once idle, and
                // attaching finds a session by its file.
                setup.without.remove(&SessionPart::Saving);
                // The same directory however each path spells it: the
                // daemon lists a workspace canonicalized, and a typed path
                // or the followed workspace's need not be. A path that does not resolve
                // is compared as written.
                let resolved = |path: &PathBuf| {
                    crate::paths::canonicalize(path).unwrap_or_else(|_| path.clone())
                };
                let agent = (resolved(&workspace) == resolved(&self.launch.cwd))
                    .then(|| self.launch.agent.clone())
                    .flatten();
                let params = SessionNewParams {
                    cwd: workspace,
                    environment: ClientEnvironment::of_this_process(),
                    agent,
                    setup,
                    parent: None,
                    grant: None,
                    worktree: new.worktree,
                };
                let new_drafts = Arc::clone(&self.new_drafts);
                let drafts = Arc::clone(&self.drafts);
                let notice = Arc::clone(&self.notice);
                self.send("start session", |daemon| async move {
                    let session = match open(&daemon, &params).await {
                        Ok(session) => session,
                        Err(error) => {
                            lock(&new_drafts).push(new);
                            return Err(error);
                        }
                    };
                    let sent = prompt(daemon, session.clone(), new.prompt.clone()).await;
                    if let Err(error) = sent {
                        // The session is there, so `m` on it tries again
                        // rather than `n`, which would open another.
                        lock(&drafts).insert(session, new.prompt);
                        *lock(&notice) = Some(format!(
                            "could not send the prompt: {error}; m on the new session retries"
                        ));
                    }
                    Ok(())
                });
            }
        }
    }

    /// The text a typing mode edits.
    fn input_mut(&mut self) -> Option<&mut String> {
        match &mut self.mode {
            Mode::Browse => None,
            Mode::Filter => Some(&mut self.filter),
            Mode::Message { text, .. } => Some(text),
            Mode::NewPrompt(new) => Some(&mut new.prompt),
            Mode::NewWorkspace(new) => Some(&mut new.path),
        }
    }

    fn typing_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('c')) => return PanelKeyOutcome::Unhandled,
            (_, KeyCode::Esc) => match std::mem::replace(&mut self.mode, Mode::Browse) {
                Mode::Filter => self.filter.clear(),
                // Kept, so a request that held it back can be answered
                // from the list first.
                Mode::Message { session, text } if !text.trim().is_empty() => {
                    lock(&self.drafts).insert(session, text);
                }
                Mode::NewWorkspace(new) | Mode::NewPrompt(new) if !new.prompt.trim().is_empty() => {
                    lock(&self.new_drafts).push(new);
                }
                Mode::Browse
                | Mode::Message { .. }
                | Mode::NewWorkspace(_)
                | Mode::NewPrompt(_) => {}
            },
            (_, KeyCode::Enter) => self.confirm(),
            (_, KeyCode::Tab) => {
                if let Mode::NewWorkspace(new) | Mode::NewPrompt(new) = &mut self.mode {
                    new.worktree = !new.worktree;
                }
            }
            (_, KeyCode::Backspace) => {
                if let Some(input) = self.input_mut() {
                    input.pop();
                }
            }
            (KeyModifiers::NONE | KeyModifiers::SHIFT, KeyCode::Char(typed)) => {
                if let Some(input) = self.input_mut() {
                    input.push(typed);
                }
            }
            _ => {}
        }
        self.select_listed();
        PanelKeyOutcome::Handled
    }

    fn browse_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        let approval = matches!(
            self.open_request(),
            Some((
                _,
                InputRequest {
                    ask: Ask::Approval(_),
                    ..
                }
            ))
        );
        match (key.modifiers, key.code) {
            (KeyModifiers::NONE, KeyCode::Up | KeyCode::Char('k')) => self.step(-1),
            (KeyModifiers::NONE, KeyCode::Down | KeyCode::Char('j')) => self.step(1),
            (KeyModifiers::NONE, KeyCode::Tab) => self.jump_to_needs_input(),
            (KeyModifiers::NONE, KeyCode::Char('/')) => self.mode = Mode::Filter,
            (KeyModifiers::NONE, KeyCode::Char('m')) => self.begin_message(),
            (KeyModifiers::NONE, KeyCode::Char('n')) => self.begin_new_session(),
            (KeyModifiers::NONE, KeyCode::Char('c')) => self.cancel(),
            (KeyModifiers::NONE, KeyCode::Char('y')) if approval => {
                self.answer(InputAnswer::AllowOnce);
            }
            (KeyModifiers::NONE, KeyCode::Char('a')) if approval => {
                self.answer(InputAnswer::AllowForSession);
            }
            (KeyModifiers::NONE, KeyCode::Char('d')) if approval => {
                self.answer(InputAnswer::Deny { reason: None });
            }
            (KeyModifiers::NONE, KeyCode::Enter) => {
                match (self.selected_run(), self.session_of_selected()) {
                    (Some(run), _) => self.attach = Some(ChildTarget::Run(run)),
                    // Already followed: closing the view shows it.
                    (None, Some(session)) if self.followed.as_ref() == Some(session) => {}
                    (None, Some(session)) => {
                        self.attach = Some(ChildTarget::Session(session.clone()));
                    }
                    (None, None) if self.selected_job().is_some() => {
                        self.say("could not attach job: no session of the daemon's started it");
                        return PanelKeyOutcome::Handled;
                    }
                    (None, None) => {}
                }
                // The shared keys close the view, which then attaches.
                return PanelKeyOutcome::Unhandled;
            }
            // A filter clears before the view closes.
            (KeyModifiers::NONE, KeyCode::Esc) if !self.filter.is_empty() => {
                self.filter.clear();
                self.select_listed();
            }
            // Close, page, and copy keys.
            _ => return PanelKeyOutcome::Unhandled,
        }
        PanelKeyOutcome::Handled
    }

    /// The body's rows at `width`, and the rows the selection takes: its
    /// own and those of what its job asks.
    fn rows(&self, width: usize) -> (Vec<Line<'static>>, Option<std::ops::Range<usize>>) {
        let mut lines = Vec::new();
        let mut selected_rows = None;
        let groups = self.groups();
        if groups.is_empty() {
            let (empty, style) = match (&self.jobs, self.filter.is_empty()) {
                (Listing::Loading, _) => ("Loading jobs".to_owned(), Theme::dim()),
                (Listing::Unreadable(error), _) => {
                    (format!("could not list jobs: {error}"), Theme::warning())
                }
                (Listing::Listed(_), true) => ("No jobs are running".to_owned(), Theme::dim()),
                (Listing::Listed(_), false) => {
                    ("No jobs match the filter".to_owned(), Theme::dim())
                }
            };
            lines.extend(indented_wrapped_lines(&empty, 1, width, style));
        }
        for group in groups {
            lines.push(Line::styled(
                format!(" {}", crate::paths::display(&group.workspace)),
                Theme::dim().add_modifier(Modifier::BOLD),
            ));
            for row in &group.rows {
                let selected = self.selected.as_ref() == Some(&row.job);
                let first = lines.len();
                lines.push(row_line(row, selected, width));
                if let Some(reason) = &row.reason {
                    let reason = truncate_one_line(reason, width.saturating_sub(5));
                    lines.push(Line::styled(format!("     {reason}"), Theme::dim()));
                }
                if selected {
                    lines.extend(self.request_lines(width));
                    selected_rows = Some(first..lines.len());
                }
            }
            lines.push(Line::default());
        }
        (lines, selected_rows)
    }

    /// The rows that stay in view under the list: the filter, the field a
    /// typing mode fills, and why the last request failed.
    fn pinned(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let filtering = matches!(self.mode, Mode::Filter);
        if filtering || !self.filter.is_empty() {
            lines.push(input_line("Filter", &self.filter, filtering, width));
        }
        match &self.mode {
            Mode::Browse | Mode::Filter => {}
            Mode::Message { session, text } => {
                let label = if self.turn_under_way(session) {
                    "Steer"
                } else {
                    "Message"
                };
                lines.push(input_line(label, text, /*typing*/ true, width));
            }
            Mode::NewWorkspace(new) => {
                lines.push(input_line(
                    "Workspace",
                    &new.path,
                    /*typing*/ true,
                    width,
                ));
                lines.push(worktree_line(new.worktree));
            }
            Mode::NewPrompt(new) => {
                lines.push(input_line(
                    "Prompt",
                    &new.prompt,
                    /*typing*/ true,
                    width,
                ));
                lines.push(worktree_line(new.worktree));
            }
        }
        if let Some(notice) = self.notice() {
            lines.extend(indented_wrapped_lines(&notice, 1, width, Theme::warning()));
        }
        lines
    }

    /// What the selected job's open request asks, under its row.
    fn request_lines(&self, width: usize) -> Vec<Line<'static>> {
        let Some((_, request)) = self.open_request() else {
            return Vec::new();
        };
        let asks = match &request.ask {
            Ask::Approval(ask) => ApprovalPrompt::of_daemon_ask(ask).summary(),
            Ask::PlanApproval(_) => {
                vec!["A plan waits for approval. Enter attach to read it".into()]
            }
            Ask::Question(question) => {
                vec![format!("{} Enter attach to answer", question.title)]
            }
            Ask::Secret(secret) => vec![format!(
                "Secret {} for {}. Enter attach to answer",
                secret.name, secret.server
            )],
            Ask::SessionSecret(secret) => vec![format!(
                "Secret {} for this session. Enter attach to answer",
                secret.name
            )],
            // `Ask` is non-exhaustive.
            _ => vec!["A request this rho cannot show. Enter attach".into()],
        };
        asks.iter()
            .flat_map(|line| indented_wrapped_lines(line, 5, width, Theme::text()))
            .collect()
    }
}

/// Hands `text` to `session`: steers its turn when one is `under_way`,
/// else starts its next. The list that said which is up to a poll old, so
/// a turn that ended or began since takes the message the other way.
async fn message(
    daemon: Arc<Daemon>,
    session: SessionId,
    text: String,
    under_way: bool,
) -> Result<(), DaemonError> {
    let steer = |daemon: Arc<Daemon>, session: SessionId, text: String| async move {
        let params = SessionSteerParams { session, text };
        daemon.request::<SessionSteer>(&params).await.map(|_| ())
    };
    let refused_as = |error: &DaemonError, code: ErrorCode| matches!(error, DaemonError::Request(error) if error.error_code() == Some(code));
    if under_way {
        match steer(Arc::clone(&daemon), session.clone(), text.clone()).await {
            Err(error) if refused_as(&error, ErrorCode::NotSteerable) => {
                prompt(daemon, session, text).await
            }
            steered => steered,
        }
    } else {
        match prompt(Arc::clone(&daemon), session.clone(), text.clone()).await {
            Err(error) if refused_as(&error, ErrorCode::SessionBusy) => {
                steer(daemon, session, text).await
            }
            prompted => prompted,
        }
    }
}

/// Opens a session as `params` say.
async fn open(daemon: &Daemon, params: &SessionNewParams) -> anyhow::Result<SessionId> {
    let opened = daemon.request::<SessionNew>(params).await?;
    // Nothing runs in a checkout the person kept it out of.
    crate::worktree::require(params.worktree, opened.worktree.as_ref())?;
    Ok(opened.session)
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a turn of `session` on `text`, as the person at this TUI.
async fn prompt(daemon: Arc<Daemon>, session: SessionId, text: String) -> Result<(), DaemonError> {
    let params = SessionPromptParams {
        session,
        content: vec![ContentBlock::Text { text }],
        timeout_ms: None,
        environment: ClientEnvironment::of_this_process(),
        idempotency_key: None,
        grant: None,
        author: PromptAuthor::Person,
    };
    daemon.request::<SessionPrompt>(&params).await.map(|_| ())
}

/// A field and its text. While `typing`, text too long for `width` keeps its
/// end and the cursor.
fn input_line(label: &str, text: &str, typing: bool, width: usize) -> Line<'static> {
    let label = format!(" {label}: ");
    let text = if typing {
        let room = width.saturating_sub(super::display_width(&label));
        truncate_keep_end(&format!("{text}█"), room)
    } else {
        text.to_owned()
    };
    Line::from(vec![
        Span::styled(label, Theme::dim()),
        Span::styled(text, Theme::text()),
    ])
}

/// Whether the session being started works in a worktree of its own.
fn worktree_line(worktree: bool) -> Line<'static> {
    let choice = if worktree {
        "new git worktree and branch"
    } else {
        "off"
    };
    Line::from(vec![
        Span::styled(" Worktree: ", Theme::dim()),
        Span::styled(choice, Theme::text()),
    ])
}

fn row_line(row: &Row, selected: bool, width: usize) -> Line<'static> {
    let marker = if selected { "▸" } else { " " };
    let nesting = match row.depth {
        0 => String::new(),
        depth => format!("{}└ ", "  ".repeat(depth - 1)),
    };
    let status_style = match row.status {
        Status::NeedsInput => Theme::warning().add_modifier(Modifier::BOLD),
        Status::Running | Status::AsksSession => Theme::accent(),
        // As the agent rail groups them (`daemon_started::state`).
        Status::Failed | Status::TimedOut => Theme::error(),
        Status::Queued
        | Status::Idle
        | Status::Completed
        | Status::Cancelled
        | Status::Interrupted
        | Status::Unknown => Theme::dim(),
    };
    let title_style = if selected {
        Theme::text_strong().add_modifier(Modifier::BOLD)
    } else {
        Theme::text()
    };
    let lead = format!(" {marker} {:<11} ", row.status.label());
    // A child leads with its agent, which names it as much as its title.
    let agent = row
        .agent
        .as_ref()
        .and_then(ChildAgent::label)
        .map(|agent| format!("{agent}  "))
        .unwrap_or_default();
    let facts: String = row.facts.iter().map(|fact| format!(" · {fact}")).collect();
    let used = [&lead, &nesting, &agent, &facts]
        .into_iter()
        .map(|text| super::display_width(text))
        .sum::<usize>();
    let title = truncate_one_line(&row.title, width.saturating_sub(used).max(1));
    Line::from(vec![
        Span::styled(lead, status_style),
        Span::styled(nesting, title_style),
        Span::styled(agent, Theme::text_strong()),
        Span::styled(title, title_style),
        Span::styled(facts, Theme::dim()),
    ])
}

impl PanelBody for JobsView {
    fn state(&self) -> &PanelState {
        &self.panel
    }

    fn state_mut(&mut self) -> &mut PanelState {
        &mut self.panel
    }

    fn title(&self) -> &str {
        "Jobs"
    }

    fn footer(&self, width: usize) -> Cow<'_, str> {
        let hints: &[Hint] = match &self.mode {
            Mode::Browse => match self.open_request() {
                Some((
                    _,
                    InputRequest {
                        ask: Ask::Approval(_),
                        ..
                    },
                )) => hints::ASK,
                Some(_) | None => hints::BROWSE,
            },
            Mode::Filter | Mode::Message { .. } => hints::INPUT,
            Mode::NewWorkspace(_) | Mode::NewPrompt(_) => hints::NEW,
        };
        hints::fit(hints, width).into()
    }

    fn body_lines(&self, width: usize, _now: Instant) -> Vec<Line<'static>> {
        self.rows(width).0
    }

    fn pinned_lines(&self, width: usize) -> Vec<Line<'static>> {
        self.pinned(width)
    }

    fn cursor_rows(&self, width: usize) -> Option<std::ops::Range<usize>> {
        self.rows(width).1
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        // A notice is of the request before this key, and only `c` right
        // after `c` confirms a cancel.
        *lock(&self.notice) = None;
        if key.code != KeyCode::Char('c') {
            self.cancel_armed = None;
        }
        match self.mode {
            Mode::Browse => self.browse_key(key),
            Mode::Filter | Mode::Message { .. } | Mode::NewWorkspace(_) | Mode::NewPrompt(_) => {
                self.typing_key(key)
            }
        }
    }

    fn close(self: Box<Self>, app: &mut App) {
        app.jobs_view_attach = self.attach;
    }
}

impl App {
    /// Opens `/jobs`.
    pub(super) fn execute_jobs_command(&mut self) -> anyhow::Result<()> {
        let session = &self.info.session.daemon;
        let view = JobsView::new(
            session.daemon(),
            session.id().map(SessionId::new),
            session.launch().clone(),
        );
        self.input_ui
            .set_composer(ComposerMode::Panel(PanelOverlay::Jobs(Box::new(view))));
        // The first list is owed now, not at the rail's next poll.
        self.owe_daemon_jobs();
        self.set_status_quiet("jobs");
        Ok(())
    }

    pub(super) fn jobs_view_open(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Panel(PanelOverlay::Jobs(_))
        )
    }

    /// Shows the daemon's `jobs` in an open `/jobs`, scrolled to the
    /// selection when the list moved it or its job began to ask.
    pub(super) fn show_jobs_view(&mut self, jobs: &[JobSummary], terminal: &DefaultTerminal) {
        if let ComposerMode::Panel(PanelOverlay::Jobs(view)) = self.input_ui.composer_mut() {
            if let (true, Some(area)) = (view.show(jobs.to_vec()), terminal_area(terminal)) {
                reveal_panel_cursor(view.as_mut(), area);
            }
        }
    }

    /// Says in an open `/jobs` that the jobs could not be read, and why.
    pub(super) fn show_jobs_unreadable(&mut self, error: String) {
        if let ComposerMode::Panel(PanelOverlay::Jobs(view)) = self.input_ui.composer_mut() {
            view.jobs = Listing::Unreadable(error);
        }
    }

    /// Reads the jobs for an open `/jobs` once this TUI's session ended with
    /// its daemon, so the view says that none runs and lists the jobs of the
    /// next one. Returns whether the view changed.
    pub(super) fn read_jobs_unfollowed(&mut self, terminal: &DefaultTerminal) -> bool {
        if !self.info.session.daemon.ended() {
            return false;
        }
        let ComposerMode::Panel(PanelOverlay::Jobs(view)) = self.input_ui.composer_mut() else {
            return false;
        };
        match view.unfollowed.poll() {
            Some(Ok(jobs)) => self.show_jobs_view(&jobs, terminal),
            Some(Err(error)) => self.show_jobs_unreadable(error),
            None => return false,
        }
        true
    }

    /// Attaches the child a closed `/jobs` asked for, in `phase`.
    pub(super) async fn attach_from_jobs_view(&mut self, phase: AttachPhase<'_>) {
        if let Some(child) = self.jobs_view_attach.take() {
            self.attach_child(child, phase).await;
        }
    }
}
