//! Serial configuration and prompt requests on the attached connection.
//!
//! The queues follow the session's [`Target`]. Before a new session opened,
//! there is nothing to send a request about it to, so those are refused,
//! while requests about the daemon (its jobs, settings, saved sessions) go
//! on its connection. While the daemon restarts
//! in place (#1713) they wait for the session to attach again, so a change
//! queued meanwhile still applies, in order, on the new connection.
//!
//! Configure can wait for an active turn (including an approval) to end. Its
//! response must never own the TUI event loop. Prompts share the queue so a
//! later prompt cannot overtake a configuration change. Rewind previews
//! share it too, so a preview sees the rows changes queued before it saved,
//! such as a `!` command's context: one that overtook them would name a tip
//! the rewind is then refused for. A prompt carries an
//! idempotency key, so one a stopping daemon refused goes again on the
//! restarted daemon without running twice (#1777). Cancel and answers
//! deliberately bypass this queue, since they may unblock that change. MCP
//! inventory reads, renames, and settings writes use an independent control
//! worker to stay usable during the turn. Its reads (`reads`) go at once,
//! beside those still unanswered, so a slow link costs them one round trip
//! together; its other requests wait for the reads before them, and the
//! reads after them wait for them.
//!
//! A change still queued here when the TUI quits is not sent: context from a
//! `!` command that finished behind a change waiting for the turn is lost
//! with the queue.

use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
};

use rho_protocol::{
    methods::{
        ConfigSet, HooksTrustSet, SessionBackgroundStop, SessionConfigure, SessionHooksReload,
        SessionInspect, SessionPrompt, SessionRename, SessionRewind, SessionRewindPreview,
    },
    BackgroundItem, ClientEnvironment, ConfigNamespace, ConfigSetParams, ConfigSetResponse,
    ConfigWriter, ContentBlock, ErrorCode, HooksReloadOutcome, HooksTrustSetParams, IdempotencyKey,
    ProcessOutputParams, PromptAuthor, SessionBackgroundStopParams, SessionChange,
    SessionConfigureParams, SessionHooksReloadParams, SessionId, SessionInspectParams,
    SessionInspectResponse, SessionPromptParams, SessionRenameParams, SessionReport,
    SessionRewindParams, SessionRewindPreviewParams, SessionRewindResponse, SettingKey, TreeNodeId,
};
use tokio::sync::{mpsc, oneshot, watch};

use self::{
    jobs_follow::JobsFollow,
    reads::{Read, Reads},
};
use super::{
    child_sessions::{Edit, Lookup, Update},
    daemon_background::BackgroundUpdate,
    daemon_events::{DaemonView, PreviewAsked},
    daemon_failure::DaemonFailure,
    daemon_options::change_failure,
    daemon_reports::ReportRefusal,
    mcp_marks::McpMark,
    missing_hooks::MissingHooksOf,
};
use crate::app::{
    daemon_client::{Daemon, Link},
    SettingOrigins,
};
use crate::config::Config;
pub(super) use settle::{Settle, SyncChange};

mod calling_sessions;
mod counted_jobs;
mod jobs_follow;
mod mcp_servers;
mod reads;
mod settle;

enum Request {
    Configure(SessionChange, Asked, Option<Arc<Link>>, Unanswered),
    Fence(oneshot::Sender<anyhow::Result<()>>),
    /// `rho/session/rewind` of `checkpoint`, held to `tip`.
    Rewind {
        checkpoint: TreeNodeId,
        tip: TreeNodeId,
    },
    /// `rho/session/rewind/preview` of `checkpoint`, asked for as `asked`
    /// says.
    RewindPreview {
        checkpoint: TreeNodeId,
        asked: PreviewAsked,
    },
    Prompt {
        content: Vec<ContentBlock>,
        author: PromptAuthor,
        pinned: Option<Arc<Link>>,
        result: oneshot::Sender<anyhow::Result<()>>,
    },
}

/// Held by a change from when it is queued until it is answered.
pub(super) type Unanswered = Arc<()>;

/// Who asked for a change, which decides whether its end is reported.
enum Asked {
    /// The app, which counts the change as pending until
    /// [`DaemonView::ConfigureFinished`]: a pick, when it moves a setting,
    /// made against `config.toml` as it was then.
    ByApp { made_on: Option<Arc<Config>> },
    /// The launch, carrying a setting to a session opened mid-turn: the
    /// app never counted it, so its end must not settle one the app did.
    AtLaunch,
}

/// Where the session's requests go, as the session publishes it.
#[derive(Clone)]
pub(super) enum Target {
    /// Before the first prompt opens the session in the daemon.
    Unopened,
    /// The connection the session is attached on, and the session's id.
    Attached { link: Arc<Link>, session: SessionId },
    /// The daemon restarts: requests wait until the session attached again.
    Reconnecting,
    /// Following ended: requests fail, but a job read asks whichever daemon
    /// runs.
    Ended,
}

pub(super) const LOST: &str = "lost the connection to the rho daemon";
pub(super) const REWIND_FAILED: &str = "could not rewind the workspace";

/// The connection and session the next request goes to, once the session
/// is attached on a connection that is still open; `None` before it opened
/// and once following ended. An attachment whose connection closed waits
/// for what the session makes of that: a reattach after a restart, or the
/// end of following.
async fn attached(target: &mut watch::Receiver<Target>) -> Option<(Arc<Link>, SessionId)> {
    let current = target
        .wait_for(|target| match target {
            Target::Attached { link, .. } => link.is_alive(),
            Target::Reconnecting => false,
            Target::Unopened | Target::Ended => true,
        })
        .await
        .ok()?;
    match &*current {
        Target::Attached { link, session } => Some((Arc::clone(link), session.clone())),
        Target::Unopened | Target::Reconnecting | Target::Ended => None,
    }
}

/// Sends a request about the daemon rather than the session with `send`:
/// on the session's attachment, as [`on_attachment`] does, or before the
/// session opened, on `daemon`'s connection, connecting when it closed.
/// `None` once following ended, or when no daemon could be reached.
pub(super) async fn on_connection<T, F, Fut>(
    target: &mut watch::Receiver<Target>,
    daemon: &Daemon,
    mut send: F,
) -> Option<Result<T, DaemonFailure>>
where
    F: FnMut(Arc<Link>) -> Fut,
    Fut: Future<Output = Result<T, DaemonFailure>>,
{
    if matches!(*target.borrow(), Target::Unopened) {
        let link = daemon.reach().await.ok()?;
        return Some(send(link).await);
    }
    on_attachment(target, |link, _| send(link))
        .await
        .map(|(_, answer)| answer)
}

/// Sends a request with `send` on the session's attachment, and returns the
/// connection it went on with the answer; `None` once following ended. The
/// daemon refuses a request as stopping, and applies none of it, once its
/// restart began, which the session hears of only after its detach is read:
/// such a request waits until the session moved off that connection and is
/// sent again, so it applies on the restarted daemon. After a stop, the
/// session's following ends instead.
pub(super) async fn on_attachment<T, F, Fut>(
    target: &mut watch::Receiver<Target>,
    mut send: F,
) -> Option<(Arc<Link>, Result<T, DaemonFailure>)>
where
    F: FnMut(Arc<Link>, SessionId) -> Fut,
    Fut: Future<Output = Result<T, DaemonFailure>>,
{
    loop {
        let (link, session) = attached(target).await?;
        let answer = send(Arc::clone(&link), session).await;
        match &answer {
            Err(error) if error.error_code() == Some(ErrorCode::DaemonStopping) => {
                target
                    .wait_for(|target| match target {
                        Target::Attached { link: current, .. } => !Arc::ptr_eq(current, &link),
                        Target::Unopened | Target::Reconnecting | Target::Ended => true,
                    })
                    .await
                    .ok()?;
            }
            _ => return Some((link, answer)),
        }
    }
}

/// Persistent reasoning belongs to the current live session. Neither an
/// opt-in nor a prompt relying on it may travel to a restarted daemon.
async fn send_request<T, F, Fut>(
    target: &mut watch::Receiver<Target>,
    pinned: Option<Arc<Link>>,
    mut send: F,
) -> Option<(Arc<Link>, Result<T, DaemonFailure>)>
where
    F: FnMut(Arc<Link>, SessionId) -> Fut,
    Fut: Future<Output = Result<T, DaemonFailure>>,
{
    let Some(pinned) = pinned else {
        return on_attachment(target, send).await;
    };
    let (link, session) = attached(target).await?;
    if !Arc::ptr_eq(&link, &pinned) {
        return None;
    }
    let answer = send(Arc::clone(&link), session).await;
    Some((link, answer))
}

/// What the TUI shows of a rewind of `checkpoint` the daemon answered
/// `answer` with, `None` when the connection was gone: nothing once it
/// applied, as the daemon's notice says what it did; a preview again once
/// the conversation moved on since the last one; else why it failed.
fn rewind_view(
    answer: Option<Result<SessionRewindResponse, DaemonFailure>>,
    checkpoint: TreeNodeId,
) -> Option<DaemonView> {
    match answer {
        Some(Ok(_)) => None,
        Some(Err(error)) if error.error_code() == Some(ErrorCode::ConversationMoved) => {
            Some(DaemonView::RewindMoved(checkpoint))
        }
        Some(Err(error)) => Some(DaemonView::Error(format!("{REWIND_FAILED}: {error}"))),
        None => Some(DaemonView::Error(format!("{REWIND_FAILED}: {LOST}"))),
    }
}

/// What the TUI shows of a report the daemon answered `answer` with.
fn report_answer(
    answer: Option<(Arc<Link>, Result<SessionInspectResponse, DaemonFailure>)>,
) -> Result<serde_json::Value, ReportRefusal> {
    match answer {
        Some((_, answer)) => answer
            .map(|answer| answer.report)
            .map_err(|error| ReportRefusal {
                busy: error.error_code() == Some(ErrorCode::SessionBusy),
                message: error.to_string(),
            }),
        None => Err(LOST.to_owned().into()),
    }
}

/// A request that must not wait behind a queued change.
enum Control {
    /// Goes at once, beside the reads still unanswered.
    Read(Read),
    /// Goes once the reads sent before it are answered; reads sent after
    /// it wait for it, but for a reload of MCP servers, which runs beside
    /// them.
    Change(Change),
}

/// A control request that may change something, or reads what one may.
enum Change {
    ChildSessions(Edit),
    /// Reloads the session's MCP servers, for `/mcp reload`.
    ReloadMcp,
    /// Changes which tools of the MCP server `identity` the user says only
    /// read.
    MarkMcpTools {
        identity: String,
        mark: McpMark,
        unsaved: Unanswered,
    },
    /// Stops a piece of the session's background work.
    StopBackground(BackgroundItem),
    Rename(String),
    /// Reloads the session's hooks, then reads its hooks report, for
    /// `/hooks`.
    ReloadHooks,
    /// A settings write, whose end `words` says.
    SetConfig {
        params: ConfigSetParams,
        words: SettingsWords,
    },
    /// Whether projects' hooks are trusted, as a person chose, whose end
    /// `words` says.
    SetHooksTrust {
        trusted: bool,
        words: SettingsWords,
    },
    /// What a person decided about syncing.
    Sync(SyncChange),
}

/// What the TUI says of a settings write once the daemon answered it.
#[derive(Clone, Debug)]
pub(super) struct SettingsWords {
    /// Names what was written in a refusal.
    pub(super) label: String,
    /// The status once it saved; `None` for a write nobody asked for by
    /// name, or where the open view shows the change itself.
    pub(super) saved: Option<String>,
}

impl SettingsWords {
    /// What a refusal begins with.
    pub(super) fn failure(&self) -> String {
        format!("could not save {}", self.label)
    }

    /// What the TUI shows of the write `params`, answered `answer`; `None`
    /// when the connection was gone.
    fn view(
        self,
        params: &ConfigSetParams,
        answer: Option<Result<ConfigSetResponse, DaemonFailure>>,
    ) -> Option<DaemonView> {
        let file = match &params.namespace {
            ConfigNamespace::Client { name } => format!("clients/{name}.toml"),
            ConfigNamespace::Agent => "config.toml".to_owned(),
            // Non-exhaustive, and the TUI writes no other.
            _ => "the settings file".to_owned(),
        };
        // The label names the setting of a single change; of several, the
        // message says which was refused.
        let named = match params.changes.as_slice() {
            [change] => Some(change.key()),
            _ => None,
        };
        self.view_of(&file, named, answer)
    }

    /// What the TUI shows of a write to `file`, answered `answer`: `named`
    /// is the setting the label already names.
    fn view_of<T>(
        self,
        file: &str,
        named: Option<&SettingKey>,
        answer: Option<Result<T, DaemonFailure>>,
    ) -> Option<DaemonView> {
        let why = match answer {
            Some(Ok(_)) => return self.saved.map(DaemonView::Status),
            Some(Err(error)) if error.error_code() == Some(ErrorCode::ConfigInvalid) => {
                format!("{file}: {error}")
            }
            Some(Err(error)) => {
                let message = error.to_string();
                named
                    .and_then(|key| message.strip_prefix(&format!("`{key}`: ")))
                    .unwrap_or(&message)
                    .to_owned()
            }
            None => LOST.to_owned(),
        };
        Some(DaemonView::SettingRefused(format!(
            "{}: {why}",
            self.failure()
        )))
    }
}

pub(super) struct DaemonRequests {
    sender: mpsc::UnboundedSender<Request>,
    pub(super) views: mpsc::UnboundedReceiver<DaemonView>,
    task: tokio::task::JoinHandle<()>,
    control: mpsc::UnboundedSender<Control>,
    control_task: tokio::task::JoinHandle<()>,
    /// Set once a change saved rows, which saves a session that had
    /// nothing saved yet.
    saved_rows: Arc<AtomicBool>,
    unanswered: Unanswered,
    /// The settings a change sent from here moved, once the daemon took it.
    picks: Arc<Mutex<SettingOrigins>>,
    unsaved_marks: Unanswered,
}

impl DaemonRequests {
    /// Sends to where `target` says the session is attached, never to a
    /// connection the session has not attached on; before it opened,
    /// requests about the daemon go on `daemon`'s, and job reads also once
    /// following ended.
    pub(super) fn new(target: watch::Receiver<Target>, daemon: Arc<Daemon>) -> Self {
        let (sender, mut requests) = mpsc::unbounded_channel();
        let (views, receiver) = mpsc::unbounded_channel();
        let (control, mut control_requests) = mpsc::unbounded_channel();
        // Names these writes, so the daemon tells them from another
        // client's (see `ConfigSetParams::writer`).
        let writer = ConfigWriter::new(uuid::Uuid::new_v4().to_string());
        let mut control_target = target.clone();
        let mut target = target;
        let control_views = views.clone();
        // Control requests bypass configure, which can wait for a turn to end.
        let control_task = tokio::spawn(async move {
            let jobs = JobsFollow::default();
            let mut reads = Reads::new();
            while let Some(change) = reads
                .next_change(&mut control_requests, |read| {
                    read.answer(control_target.clone(), &daemon, &jobs, &control_views)
                })
                .await
            {
                match change {
                    Change::Sync(change) => {
                        change
                            .carry_out(&mut control_target, &daemon, &control_views)
                            .await;
                    }
                    // Starting servers can take minutes, so the reload runs
                    // beside the other control requests rather than ahead of
                    // them.
                    Change::ReloadMcp => {
                        let mut target = control_target.clone();
                        let views = control_views.clone();
                        tokio::spawn(async move {
                            let result = mcp_servers::reload(&mut target).await;
                            let _ = views.send(DaemonView::McpReloaded(result));
                        });
                    }
                    Change::MarkMcpTools {
                        identity,
                        mark,
                        unsaved,
                    } => {
                        let marked =
                            mcp_servers::mark(&mut control_target, &identity, &mark, unsaved).await;
                        let _ = control_views.send(marked);
                    }
                    // A process has a grace to end in, so the stop runs
                    // beside the other control requests.
                    Change::StopBackground(item) => {
                        let mut target = control_target.clone();
                        let views = control_views.clone();
                        tokio::spawn(async move {
                            let answer = on_attachment(&mut target, |link, session| {
                                let work = item.clone();
                                async move {
                                    link.ask::<SessionBackgroundStop>(
                                        &SessionBackgroundStopParams { session, work },
                                    )
                                    .await
                                }
                            })
                            .await;
                            let error = match answer {
                                Some((_, Ok(_))) => return,
                                // The daemon's refusal of a stop says so itself.
                                Some((_, Err(error)))
                                    if error.error_code() == Some(ErrorCode::InvalidParams) =>
                                {
                                    error.to_string()
                                }
                                Some((_, Err(error))) => {
                                    format!("could not stop background work: {error}")
                                }
                                None => format!("could not stop background work: {LOST}"),
                            };
                            let _ =
                                views.send(DaemonView::Background(BackgroundUpdate::NotStopped {
                                    item,
                                    error,
                                }));
                        });
                    }
                    Change::ReloadHooks => {
                        let answer =
                            on_attachment(&mut control_target, |link, session| async move {
                                let reload = link
                                    .ask::<SessionHooksReload>(&SessionHooksReloadParams::new(
                                        session.clone(),
                                    ))
                                    .await;
                                let outcome = match reload {
                                    Ok(answer) => Some(answer.outcome),
                                    // A daemon from before the method reloads
                                    // the hooks as it reads them.
                                    Err(error)
                                        if error.error_code()
                                            == Some(ErrorCode::MethodNotFound) =>
                                    {
                                        None
                                    }
                                    Err(error) => return Err(error),
                                };
                                let report = link
                                    .ask::<SessionInspect>(&SessionInspectParams {
                                        session,
                                        report: SessionReport::Hooks,
                                    })
                                    .await;
                                Ok((outcome, report))
                            })
                            .await;
                        let answer = answer.map(|(link, reloaded)| {
                            let report = reloaded.and_then(|(outcome, report)| {
                                let refused = match outcome {
                                    Some(HooksReloadOutcome::Refused { reason }) => Some(reason),
                                    Some(HooksReloadOutcome::Reloaded) | None => None,
                                    Some(_) => Some(
                                        "this rho does not know the daemon's answer".to_owned(),
                                    ),
                                };
                                let _ = control_views.send(DaemonView::HooksReloaded { refused });
                                report
                            });
                            (link, report)
                        });
                        let _ = control_views.send(DaemonView::Report {
                            report: SessionReport::Hooks,
                            result: report_answer(answer),
                        });
                    }
                    Change::ChildSessions(edit) => {
                        // A daemon that can't apply it during a turn answers
                        // after the turn, which must not hold up the queue.
                        let mut target = control_target.clone();
                        let views = control_views.clone();
                        tokio::spawn(async move {
                            let result = edit.send(&mut target).await;
                            let _ = views.send(DaemonView::ChildSessions(Update::Saved(result)));
                        });
                    }
                    Change::Rename(title) => {
                        let answer = on_attachment(&mut control_target, |link, session| {
                            let title = title.clone();
                            async move {
                                link.ask::<SessionRename>(&SessionRenameParams { session, title })
                                    .await
                            }
                        })
                        .await;
                        // The session's TitleChanged says the rename landed.
                        let error = match answer {
                            Some((_, Ok(_))) => continue,
                            Some((_, Err(error))) => error.to_string(),
                            None => LOST.to_owned(),
                        };
                        let _ = control_views.send(DaemonView::Error(format!(
                            "could not rename session: {error}"
                        )));
                    }
                    Change::SetConfig { mut params, words } => {
                        params.writer = Some(writer.clone());
                        let answer = on_connection(&mut control_target, &daemon, |link| {
                            let params = params.clone();
                            async move { link.ask::<ConfigSet>(&params).await }
                        })
                        .await;
                        // `rho/config/changed`, not this response, updates
                        // what the TUI shows.
                        if let Some(view) = words.view(&params, answer) {
                            let _ = control_views.send(view);
                        }
                    }
                    Change::SetHooksTrust { trusted, words } => {
                        let answer =
                            on_connection(&mut control_target, &daemon, |link| async move {
                                link.ask::<HooksTrustSet>(&HooksTrustSetParams::new(trusted))
                                    .await
                            })
                            .await;
                        // `rho/config/changed` updates what the TUI shows.
                        let view = words.view_of("config.toml", /*named*/ None, answer);
                        if let Some(view) = view {
                            let _ = control_views.send(view);
                        }
                    }
                }
            }
        });
        let saved_rows = Arc::new(AtomicBool::new(false));
        let saved = Arc::clone(&saved_rows);
        let picks = Arc::new(Mutex::new(SettingOrigins::default()));
        let picked = Arc::clone(&picks);
        let task = tokio::spawn(async move {
            while let Some(request) = requests.recv().await {
                match request {
                    Request::Fence(done) => {
                        let _ = done.send(Ok(()));
                    }
                    Request::Configure(change, asked, pinned, _unanswered) => {
                        let failure = change_failure(&change);
                        let saves_rows = matches!(
                            change,
                            SessionChange::Context { .. } | SessionChange::AddDirectory { .. }
                        );
                        let answer = send_request(&mut target, pinned, |link, session| {
                            let change = change.clone();
                            async move {
                                link.ask::<SessionConfigure>(&SessionConfigureParams {
                                    session,
                                    change,
                                })
                                .await
                            }
                        })
                        .await;
                        let error = match answer {
                            Some((link, answer)) => {
                                link.fence().await;
                                answer.err().map(|error| error.to_string())
                            }
                            None => Some(LOST.to_owned()),
                        };
                        if error.is_none() && saves_rows {
                            saved.store(true, Ordering::Relaxed);
                        }
                        if let Asked::ByApp { made_on } = asked {
                            if let (None, Some(made_on)) = (&error, made_on) {
                                picked
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .choose(&change, made_on);
                            }
                            let _ = views.send(DaemonView::ConfigureFinished {
                                refused: error.is_some(),
                            });
                        }
                        if let Some(error) = error {
                            let _ = views.send(DaemonView::Error(format!("{failure}: {error}")));
                        }
                        // OptionsChanged, not an optimistic local update, is
                        // authoritative. The response describes the same change.
                    }
                    // What became of the files every client reads in the
                    // notice the daemon sends; a conversation that moved on
                    // since the preview is previewed again.
                    Request::Rewind { checkpoint, tip } => {
                        let answer = on_attachment(&mut target, |link, session| {
                            let params =
                                SessionRewindParams::new(session, checkpoint.clone(), tip.clone());
                            async move { link.ask::<SessionRewind>(&params).await }
                        })
                        .await;
                        let answer = match answer {
                            Some((link, answer)) => {
                                link.fence().await;
                                Some(answer)
                            }
                            None => None,
                        };
                        if let Some(view) = rewind_view(answer, checkpoint) {
                            let _ = views.send(view);
                        }
                    }
                    Request::RewindPreview { checkpoint, asked } => {
                        let answer = on_attachment(&mut target, |link, session| {
                            let params =
                                SessionRewindPreviewParams::new(session, checkpoint.clone());
                            async move { link.ask::<SessionRewindPreview>(&params).await }
                        })
                        .await;
                        // Fenced as a rewind is, so a turn's end read before
                        // the answer reaches the App first, and does not
                        // close the confirmation it opens.
                        let answer = match answer {
                            Some((link, answer)) => {
                                link.fence().await;
                                answer.map(Box::new).map_err(|error| error.to_string())
                            }
                            None => Err(LOST.to_owned()),
                        };
                        let _ = views.send(DaemonView::RewindPreview {
                            checkpoint,
                            asked,
                            answer,
                        });
                    }
                    // One key for every send of this prompt: a stopping
                    // daemon may refuse a prompt its turn already saved,
                    // and the restarted daemon then answers with that turn
                    // instead of running the prompt again.
                    Request::Prompt {
                        content,
                        author,
                        pinned,
                        result,
                    } => {
                        let key = IdempotencyKey::new(uuid::Uuid::new_v4().to_string());
                        let answer = send_request(&mut target, pinned, |link, session| {
                            let params = SessionPromptParams {
                                session,
                                content: content.clone(),
                                timeout_ms: None,
                                environment: ClientEnvironment::of_this_process(),
                                idempotency_key: Some(key.clone()),
                                grant: None,
                                author,
                            };
                            async move {
                                let answer = link.ask::<SessionPrompt>(&params).await;
                                link.fence().await;
                                answer
                            }
                        })
                        .await;
                        let response = match answer {
                            Some((_, answer)) => answer.map(|_| ()).map_err(anyhow::Error::new),
                            None => Err(anyhow::anyhow!(LOST)),
                        };
                        let _ = result.send(response);
                    }
                }
            }
        });
        Self {
            sender,
            views: receiver,
            task,
            control,
            control_task,
            saved_rows,
            picks,
            unsaved_marks: Unanswered::default(),
            unanswered: Unanswered::default(),
        }
    }

    /// How many changes the daemon has yet to answer. It has at most the
    /// first; dropping this drops the rest.
    pub(super) fn unanswered_changes(&self) -> usize {
        Arc::strong_count(&self.unanswered) - 1
    }

    /// The settings a pick sent from here moved, as chosen, once the
    /// daemon took it: one it refused stays where it came from.
    pub(super) fn picks(&self) -> SettingOrigins {
        self.picks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a change sent from here saved rows to the session.
    pub(super) fn saved_rows(&self) -> bool {
        self.saved_rows.load(Ordering::Relaxed)
    }

    /// As [`Self::saved_rows`], once the requests go to a new session, which
    /// saved none.
    pub(super) fn take_saved_rows(&self) -> bool {
        self.saved_rows.swap(false, Ordering::Relaxed)
    }

    pub(super) fn request_mcp(&self) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::Mcp))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn reload_mcp(&self) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::ReloadMcp))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Changes which tools of the MCP server `identity` the user says only
    /// read; the servers then arrive as [`DaemonView::McpMarked`].
    pub(super) fn mark_mcp_tools(&self, identity: String, mark: McpMark) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::MarkMcpTools {
                identity,
                mark,
                unsaved: Arc::clone(&self.unsaved_marks),
            }))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// How many marks have not arrived as [`DaemonView::McpMarked`] yet.
    pub(super) fn unsaved_marks(&self) -> usize {
        Arc::strong_count(&self.unsaved_marks) - 1
    }

    /// Reads the hooks the session runs without. Nothing is asked once
    /// following ended.
    pub(super) fn read_missing_hooks(&self, of: MissingHooksOf) {
        let _ = self.control.send(Control::Read(Read::MissingHooks(of)));
    }

    pub(super) fn inspect(&self, report: SessionReport) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::Inspect(report)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn reload_hooks(&self) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::ReloadHooks))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn request_jobs(&self) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::Jobs))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn request_processes(
        &self,
        output: Option<ProcessOutputParams>,
    ) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::Processes(output)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn read_child_sessions(&self, lookup: Lookup) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::ChildSessions(lookup)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn edit_child_sessions(&self, edit: Edit) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::ChildSessions(edit)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn request_background_ended(&self) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::BackgroundEnded))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn stop_background(&self, item: BackgroundItem) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::StopBackground(item)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    pub(super) fn rename(&self, title: String) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::Rename(title)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Writes settings without waiting for the active turn.
    pub(super) fn set_config(
        &self,
        params: ConfigSetParams,
        words: SettingsWords,
    ) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::SetConfig { params, words }))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Saves whether projects' hooks are trusted, without waiting for the
    /// active turn.
    pub(super) fn set_hooks_trust(
        &self,
        trusted: bool,
        words: SettingsWords,
    ) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::SetHooksTrust { trusted, words }))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Reads what this machine syncs; it arrives as [`DaemonView::Sync`].
    pub(super) fn request_sync(&self) -> anyhow::Result<()> {
        self.control
            .send(Control::Read(Read::Sync))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Carries out what a person decided about syncing, without waiting for
    /// the active turn; what came of it arrives as a view.
    pub(super) fn change_sync(&self, change: SyncChange) -> anyhow::Result<()> {
        self.control
            .send(Control::Change(Change::Sync(change)))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Queues a change; one that moves a setting is a pick, made against
    /// `made_on`, `config.toml` as it is now.
    pub(super) fn configure(
        &self,
        change: SessionChange,
        made_on: Option<Arc<Config>>,
        pinned: Option<Arc<Link>>,
    ) -> anyhow::Result<()> {
        self.sender
            .send(Request::Configure(
                change,
                Asked::ByApp { made_on },
                pinned,
                Arc::clone(&self.unanswered),
            ))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Queues a rewind of `checkpoint` held to `tip`, the node its preview
    /// was planned at.
    pub(super) fn rewind(&self, checkpoint: TreeNodeId, tip: TreeNodeId) -> anyhow::Result<()> {
        self.sender
            .send(Request::Rewind { checkpoint, tip })
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Queues a preview of the rewind of `checkpoint`, behind the changes
    /// queued before it; its answer arrives as [`DaemonView::RewindPreview`].
    pub(super) fn preview_rewind(
        &self,
        checkpoint: TreeNodeId,
        asked: PreviewAsked,
    ) -> anyhow::Result<()> {
        self.sender
            .send(Request::RewindPreview { checkpoint, asked })
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Queues a launch setting for a session opened mid-turn. A refusal
    /// still shows as an error; nothing reports that it finished.
    pub(super) fn carry(&self, change: SessionChange) -> anyhow::Result<()> {
        self.sender
            .send(Request::Configure(
                change,
                Asked::AtLaunch,
                /*pinned*/ None,
                Arc::clone(&self.unanswered),
            ))
            .map_err(|_| anyhow::anyhow!(LOST))
    }

    /// Let a prompt check the effects of changes ahead of it. Each
    /// configure fences its notifications before the queue moves on.
    pub(super) fn fence(&self) -> anyhow::Result<oneshot::Receiver<anyhow::Result<()>>> {
        let (done, answer) = oneshot::channel();
        self.sender
            .send(Request::Fence(done))
            .map_err(|_| anyhow::anyhow!(LOST))?;
        Ok(answer)
    }

    /// Queues a prompt; its answer arrives on the receiver. Whoever waits
    /// on it must keep reading the session's detaches meanwhile: the prompt
    /// may wait behind a change that waits for the session to reattach.
    pub(super) fn prompt(
        &self,
        content: Vec<ContentBlock>,
        author: PromptAuthor,
        pinned: Option<Arc<Link>>,
    ) -> anyhow::Result<oneshot::Receiver<anyhow::Result<()>>> {
        let (result, response) = oneshot::channel();
        self.sender
            .send(Request::Prompt {
                content,
                author,
                pinned,
                result,
            })
            .map_err(|_| anyhow::anyhow!(LOST))?;
        Ok(response)
    }
}

impl Drop for DaemonRequests {
    fn drop(&mut self) {
        self.task.abort();
        self.control_task.abort();
    }
}
