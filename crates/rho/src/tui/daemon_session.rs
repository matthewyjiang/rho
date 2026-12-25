//! The daemon session the TUI follows (#1667; see `app/interactive.rs`).
//!
//! A new session does not exist in the daemon until its first prompt:
//! [`DaemonSession::draft`] only connects (`app::daemon_client`, which
//! starts the daemon when none runs), and shows the options the session
//! will open with, which the person may change meanwhile (`draft`). The
//! first prompt opens it with them and attaches, as does a command that reads
//! the live session (`/mcp`, `/context`), so opening the TUI, or `/new`,
//! and quitting leaves no session behind. Context a `!` command or
//! `/remember` adds meanwhile goes with the first prompt; quitting before
//! one drops it. [`DaemonSession::open`]
//! resumes a saved session and attaches to it: at launch before the TUI
//! takes the terminal, so a refusal reads as an ordinary startup error, and
//! again for each session the TUI switches to (`daemon_switch`). A daemon of
//! another build than the TUI shows its notice at launch and after each
//! reattach, not for a switch. The app loop then waits on
//! [`next_views`], which maps what the daemon sent since through
//! [`DaemonEvents`]: the reset replay of the saved conversation first, then
//! live events. Once the replay is over, the job state the attach answered
//! with says whether a turn runs, and the input requests still open show.
//!
//! The TUI prompts, cancels, steers, and withdraws steers through it
//! (`daemon_turn`), and answers and holds input requests (`daemon_answers`);
//! configures options through a background request queue. Once connected,
//! it registers the `tui` client's settings and reads the daemon's
//! (`daemon_settings`), whose changes then arrive with the session's views;
//! settings writes bypass that queue. Quitting closes
//! the connection, which detaches the session without cancelling its turn.
//! A lagged attachment resumes after its last cursor, preserving the
//! transcript for a tail replay or replacing it for a reset. One the daemon
//! detached as restarting, for an upgrade or `rho daemon restart` (#1713),
//! attaches again on a new connection once the old one closed, which waits
//! for the restarted daemon, and resets; one that had saved nothing, which
//! the restarted daemon cannot reopen, is replaced by a new session, as is
//! one opened without saving, whose conversation is lost with it. One whose
//! daemon stopped attaches the same way once a daemon runs again, which only
//! a message or a command that reads the session starts (`follow`). The exit
//! receipt offers to resume a session once it is saved: resumed, titled, past
//! its first prompt, or given context (`/remember`, a `!` command's output).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context;
use rho_protocol::{
    display::NotificationSubject, methods::SessionAttachQueried, ClientEnvironment, ContentBlock,
    DetachReason, SessionAttachAnswer, SessionAttachParams, SessionAttachQuery, SessionId,
    SessionNewParams, SessionOptions,
};
use tokio::sync::{mpsc, oneshot, watch};

use super::daemon_launch::{DaemonLaunch, DaemonTarget, InitialSettings};
use super::{
    daemon_background::BackgroundUpdate,
    daemon_events::{DaemonEvents, DaemonView},
    daemon_requests::{DaemonRequests, Target},
    daemon_settings::DaemonSettings,
    daemon_settings_read::{load_settings, settings_loaded},
    model_switch::LaunchSwitch,
    notification_card_render::fits_its_title,
};
use crate::{
    app::{
        available_auths,
        daemon_client::{Daemon, Link, LoginEvent, Part, Routed, SettingsChange, StreamPosition},
        DraftOptions, SettingOrigins,
    },
    credential_store::AppCredentialStore,
    daemon::DAEMON_RESTART_TIMEOUT,
};

mod attach;
mod auth;
mod commands;
mod draft;
mod follow;
mod initial_settings;
mod leave;
mod mcp;
mod models;
mod queue;
mod relink;
mod requests;
mod tool_sources;
mod turn_requests;

use attach::{Attached, Connection};
pub(in crate::tui) use commands::RefreshedCommands;
use draft::Draft;
pub(in crate::tui) use follow::CameBack;
use follow::{EndedLink, Follow};
pub(in crate::tui) use mcp::DaemonMcp;
pub(in crate::tui) use queue::AlreadySent;
use queue::{may_have_saved, Unconfirmed};
use relink::{Reattached, Relink};
use tool_sources::ToolSources;

const LOST: &str = "lost the connection to the rho daemon";

/// Why a request about the session waits for nothing before it opened.
const NOT_OPENED: &str = "the session opens with its first prompt";

/// Shown while the TUI reconnects to a restarting daemon.
const RECONNECTING: &str = "rho daemon restarting; reconnecting";

/// One daemon session the TUI follows.
pub(crate) struct DaemonSession {
    /// Holds the connection; dropping it closes the connection, which
    /// detaches the session.
    daemon: Arc<Daemon>,
    /// What `/new` and a resume from here open their session with; its
    /// `cwd` is the followed session's workspace.
    launch: DaemonLaunch,
    /// `rho/config/changed` for the settings last read, on the
    /// connection the session is attached on.
    settings_changes: mpsc::UnboundedReceiver<SettingsChange>,
    /// Where the session's requests go.
    target: watch::Sender<Target>,
    /// Views made outside the event stream, shown with the next views:
    /// the attach response's, such as the reset replay's
    /// [`DaemonView::Clear`], a draft's options, and a refused answer's or
    /// hold's.
    pending: Vec<DaemonView>,
    requests: Option<DaemonRequests>,
    /// The events of the interactive login under way, if any.
    logins: Option<mpsc::UnboundedReceiver<LoginEvent>>,
    /// The last prompt, while nobody knows whether the daemon has it.
    unconfirmed: Option<Unconfirmed>,
    following: Following,
}

/// Whether the session exists in the daemon yet.
enum Following {
    /// Not until the first prompt opens it with these settings.
    Draft(Box<Draft>),
    Attached(Box<Attachment>),
}

/// A session the daemon opened and the TUI attached to.
struct Attachment {
    id: SessionId,
    /// Whether the session has something to resume, so the exit
    /// receipt offers to: it was resumed, has a title, or took a
    /// prompt. One that keeps no file never has (see `keeps_file`).
    saved: bool,
    /// Whether the daemon saves the session: not one opened without
    /// saving, as `--no-save` opens them.
    keeps_file: bool,
    /// What opened the session, while it was opened new: a restarted
    /// daemon cannot reopen it until it saves, so it opens a new one.
    opened: Option<SessionNewParams>,
    workspace: PathBuf,
    routed: mpsc::UnboundedReceiver<Routed>,
    /// The session's options as the daemon last reported them.
    options: Option<SessionOptions>,
    /// Which of them were chosen before the first prompt opened the
    /// session, which `/new` carries to the session it opens with those
    /// picked since (`DaemonRequests::picks`) where `config.toml` still
    /// holds them; the rest it takes from config. A resumed session's
    /// launch flags are the launch's (`DaemonLaunch::flags`).
    origins: SettingOrigins,
    events: DaemonEvents,
    /// Which of the attachment's events are its replay.
    position: StreamPosition,
    follow: Follow,
    /// Whether the session's tool sources still load.
    tool_sources: ToolSources,
    /// The one watch of them while they load, started by each attach:
    /// the first, and the one after a daemon restart. Only it says they
    /// have loaded.
    tool_source_watch: Option<tool_sources::Watch>,
}

impl Attachment {
    /// Whether the daemon has a file for the session; `requests` says
    /// whether a change saved rows to it.
    fn is_saved(&self, requests: Option<&DaemonRequests>) -> bool {
        self.keeps_file && (self.saved || requests.is_some_and(DaemonRequests::saved_rows))
    }
}

impl DaemonSession {
    /// Resumes saved session `id` as `launch` says, attaches to it, and
    /// applies `settings`, at launch. The daemon starts when none runs.
    /// A daemon of another build than this process shows its notice,
    /// once: a session the TUI switches to reaches the same daemon.
    pub(crate) async fn open(
        launch: DaemonLaunch,
        id: SessionId,
        settings: InitialSettings,
    ) -> anyhow::Result<Self> {
        let mut session = Self::follow(launch, id, settings).await?;
        session.show_skew().await;
        Ok(session)
    }

    /// Connects to the daemon, which starts when none runs, for a new
    /// session the first prompt opens with `options`, at launch. A daemon
    /// of another build shows its notice, as [`Self::open`] says.
    pub(crate) async fn draft(launch: DaemonLaunch, options: DraftOptions) -> anyhow::Result<Self> {
        let mut session = Self::drafted(launch, options).await?;
        session.show_skew().await;
        Ok(session)
    }

    /// Shows the notice of a daemon of another build than this process.
    async fn show_skew(&mut self) {
        let skew = self.daemon.current().await.and_then(|link| link.skew());
        if let Some(skew) = skew {
            self.pending.push(DaemonView::Notice(skew.to_string()));
        }
    }

    /// Resumes saved session `id` as `launch` says, on a connection of its
    /// own, attaches to it, and applies `settings`. The daemon starts when
    /// none runs.
    async fn follow(
        launch: DaemonLaunch,
        id: SessionId,
        settings: InitialSettings,
    ) -> anyhow::Result<Self> {
        let Connection {
            daemon,
            link: settings_link,
            settings_changes,
        } = Connection::open().await?;
        // The daemon answers requests concurrently: the settings read
        // while the session attaches.
        let (read, attached) = tokio::join!(
            load_settings(&settings_link),
            Self::attach(&daemon, id, /*opened*/ None, &launch, settings),
        );
        let Attached {
            attachment,
            link,
            views,
            queued,
        } = attached?;
        // `/new` opens in the followed session's workspace, where the TUI
        // moves to follow a session found elsewhere (`Ctrl+T`, `--resume`).
        // Not to a folder of the bot, where nobody else opens one.
        let is_bots = crate::paths::rho_dir()
            .is_ok_and(|home| crate::paths::bot_place(&attachment.workspace, &home).is_some());
        let launch = match is_bots {
            true => launch,
            false => DaemonLaunch {
                cwd: attachment.workspace.clone(),
                ..launch
            },
        };
        let (target, requests) = watch::channel(Target::Attached {
            link,
            session: attachment.id.clone(),
        });
        let mut pending = views;
        pending.push(settings_loaded(read));
        let session = Self {
            requests: Some(DaemonRequests::new(requests, Arc::clone(&daemon))),
            daemon,
            launch,
            settings_changes,
            target,
            pending,
            logins: None,
            unconfirmed: None,
            following: Following::Attached(Box::new(attachment)),
        };
        for change in queued {
            session
                .requests
                .as_ref()
                .expect("attached session has requests")
                .carry(change)?;
        }
        Ok(session)
    }

    /// A session whose attachment has already ended, for tests that need an
    /// app but no daemon: it never connects, sends no views, and its
    /// requests fail.
    #[cfg(test)]
    pub(in crate::tui) fn ended_for_tests(cwd: PathBuf) -> Self {
        use rho_protocol::{JobState, Replay};

        let response = crate::app::daemon_client::test_support::attach_response(
            Replay::Reset,
            /*replay_events*/ 0,
            JobState::Idle,
            /*turn*/ None,
        );
        Self {
            daemon: Arc::new(Daemon::for_frontend()),
            launch: DaemonLaunch {
                cwd: cwd.clone(),
                agent: None,
                setup: rho_protocol::SessionSetup::default(),
                config: Arc::default(),
                flags: SettingOrigins::default(),
                config_file: Arc::default(),
                capabilities: None,
                definition: Arc::new(
                    crate::agent::AgentCatalog::discover_with_home(&cwd, /*home*/ None)
                        .and_then(|catalog| {
                            Ok(catalog
                                .find(crate::agent::DEFAULT_AGENT_ID)?
                                .definition
                                .clone())
                        })
                        .expect("the built-in default agent"),
                ),
            },
            settings_changes: mpsc::unbounded_channel().1,
            target: watch::channel(Target::Ended).0,
            pending: Vec::new(),
            requests: None,
            logins: None,
            unconfirmed: None,
            following: Following::Attached(Box::new(Attachment {
                position: StreamPosition::attached(&response),
                id: SessionId::new("test-session"),
                saved: false,
                keeps_file: true,
                opened: None,
                workspace: cwd,
                routed: mpsc::unbounded_channel().1,
                options: None,
                origins: SettingOrigins::default(),
                events: DaemonEvents::default(),
                follow: Follow::Ended(LOST),
                tool_sources: ToolSources::Loaded,
                tool_source_watch: None,
            })),
        }
    }

    /// This session, as one the daemon has saved.
    #[cfg(test)]
    pub(in crate::tui) fn saved_for_tests(mut self) -> Self {
        if let Following::Attached(attachment) = &mut self.following {
            attachment.saved = true;
        }
        self
    }

    /// Follows `target` in this session's place, on a connection of its
    /// own: with this launch's setup, and a new session as
    /// [`Self::new_session_options`] says. This session keeps running in
    /// the daemon when the caller detaches it.
    pub(in crate::tui) async fn open_sibling(&self, target: DaemonTarget) -> anyhow::Result<Self> {
        match target {
            DaemonTarget::New => {
                let options = self.new_session_options().await;
                Self::drafted(self.launch.clone(), options).await
            }
            DaemonTarget::Resume(id) => {
                Self::follow(self.launch.clone(), id, InitialSettings::Kept).await
            }
        }
    }

    /// The options of a session `/new` opens in this one's place:
    /// `config.toml` as it is now, the launch's flags over it, and over
    /// both the settings of this session a flag or a pick chose, but for
    /// one `config.toml` changed since it was chosen, so a config edit
    /// applies to the next new session while a choice made after it holds.
    async fn new_session_options(&self) -> DraftOptions {
        let auths = available_auths(Arc::new(AppCredentialStore)).await;
        let (options, chosen, added_dirs) = match &self.following {
            Following::Draft(draft) => (
                Some(draft.options.options()),
                draft.options.origins().clone(),
                draft.options.added_dirs().to_vec(),
            ),
            Following::Attached(attachment) => (
                attachment.options.clone(),
                attachment.origins.clone().with_picks(
                    &self
                        .requests
                        .as_ref()
                        .map(DaemonRequests::picks)
                        .unwrap_or_default(),
                ),
                self.launch.setup.additional_directories.clone(),
            ),
        };
        // A file that does not load fails the session's first prompt; the
        // draft keeps the launch's settings meanwhile.
        let (config, flags, chosen) = match self.launch.config_now() {
            Some((config, file)) => (
                config,
                self.launch.flags.clone().holding_on(&file),
                chosen.holding_on(&file),
            ),
            None => (
                (*self.launch.config).clone(),
                self.launch.flags.clone(),
                chosen,
            ),
        };
        // The same setup lists the same commands.
        let commands = options
            .as_ref()
            .map(|options| options.commands.clone())
            .unwrap_or_default();
        let flagged = DraftOptions::new(
            (*self.launch.config).clone(),
            auths.clone(),
            Vec::new(),
            Vec::new(),
        )
        .options();
        let mut draft = DraftOptions::new(config, auths, commands, added_dirs);
        draft.carry(&flagged, &flags);
        if let Some(options) = &options {
            draft.carry(options, &chosen);
        }
        draft
    }

    /// The followed session's attachment, once the daemon opened it.
    fn attachment(&self) -> Option<&Attachment> {
        match &self.following {
            Following::Attached(attachment) => Some(attachment),
            Following::Draft(_) => None,
        }
    }

    /// Whether switching the followed session to another model would hand
    /// conversation off, as its events tell: never for a draft.
    pub(in crate::tui) fn has_conversation(&self) -> bool {
        self.attachment()
            .is_some_and(|attachment| attachment.events.has_conversation())
    }

    /// Whether the launch's switch waits for the replay's end.
    pub(in crate::tui) fn holds_launch_switch(&self) -> bool {
        self.attachment()
            .is_some_and(|attachment| attachment.events.holds_launch_switch())
    }

    /// The session's id, once a resume, saved title, or catalog lookup
    /// confirmed it has something to resume.
    pub(crate) fn saved_id(&self) -> Option<&str> {
        self.attachment()
            .filter(|attachment| attachment.is_saved(self.requests.as_ref()))
            .map(|attachment| attachment.id.as_str())
    }

    /// What this launch opens its sessions with.
    pub(in crate::tui) fn launch(&self) -> &DaemonLaunch {
        &self.launch
    }

    /// The daemon the session runs in, for requests about its other
    /// sessions and jobs.
    pub(in crate::tui) fn daemon(&self) -> Arc<Daemon> {
        Arc::clone(&self.daemon)
    }

    /// The directory the session works in, as the daemon reports it, or
    /// the launch's before the session opened.
    pub(crate) fn workspace(&self) -> &Path {
        self.attachment()
            .map_or(&self.launch.cwd, |attachment| &attachment.workspace)
    }

    /// What the daemon sent since the last call, mapped; waits for a
    /// notification or reattach response. Queued replay events read as
    /// one batch rather than one frame per event.
    ///
    /// Cancel-safe: the reattach future stays in the session, and no
    /// queued views are taken until the wait finishes.
    pub(super) async fn next_views(&mut self) -> Vec<DaemonView> {
        if let Some(mut views) = self.finish_reattach().await {
            self.take_settings_changes(&mut views);
            return views;
        }
        // Views already queued, such as the settings first read, go
        // out before anything that arrives later, so a change never
        // lands before the settings it changes. Taken only once the
        // wait below ends, so cancelling it loses nothing.
        if !self.pending.is_empty() {
            let mut views = std::mem::take(&mut self.pending);
            self.take_settings_changes(&mut views);
            return views;
        }
        let mut views = Vec::new();
        tokio::select! {
            biased;
            next = next_of(&mut self.following) => match next {
                Next::Routed(routed) => self.read(routed, &mut views),
                Next::ToolSourcesLoaded => views.push(DaemonView::ToolSourcesLoaded),
                Next::Back(reattached) => views.extend(self.reattached(*reattached)),
            },
            Some(error) = next_request_view(&mut self.requests) => {
                views.push(error);
            }
            Some(changed) = self.settings_changes.recv() => {
                views.push(DaemonView::of_settings(changed));
            }
            Some(update) = auth::next_login(&mut self.logins) => {
                views.push(DaemonView::Login(update));
            }
        }
        // A settings change that arrived meanwhile rides along, so a
        // streaming turn's events never hold it back.
        self.take_settings_changes(&mut views);
        views
    }

    /// Appends every settings change and login step already received,
    /// after `views`: neither waits for the session's events to pause.
    fn take_settings_changes(&mut self, views: &mut Vec<DaemonView>) {
        while let Ok(changed) = self.settings_changes.try_recv() {
            views.push(DaemonView::of_settings(changed));
        }
        views.extend(auth::take_logins(&mut self.logins).map(DaemonView::Login));
    }

    /// What the daemon sent since the last call, mapped, without
    /// waiting: what a request's response already let through.
    pub(in crate::tui) fn take_views(&mut self) -> Vec<DaemonView> {
        let mut views = std::mem::take(&mut self.pending);
        if let Some(requests) = &mut self.requests {
            while let Ok(error) = requests.views.try_recv() {
                views.push(error);
            }
        }
        self.take_settings_changes(&mut views);
        let first = match &mut self.following {
            Following::Attached(attachment) if matches!(attachment.follow, Follow::Live) => {
                attachment.routed.try_recv().ok()
            }
            Following::Attached(_) | Following::Draft(_) => None,
        };
        if let Some(first) = first {
            self.read(Some(first), &mut views);
        }
        views
    }

    /// Maps `first` and everything queued behind it into `views`;
    /// `None` is a closed route.
    fn read(&mut self, first: Option<Routed>, views: &mut Vec<DaemonView>) {
        let mut next = first;
        loop {
            let Following::Attached(attachment) = &mut self.following else {
                return;
            };
            match next {
                Some(Routed::Event {
                    seq,
                    event,
                    origin,
                    notification,
                    ..
                }) => {
                    let part = attachment.position.observe(seq);
                    match &event {
                        rho_protocol::SessionEvent::TitleChanged { .. } => attachment.saved = true,
                        // Only an actual change publishes this live. Every reset
                        // replay carries defaults, even before the first save.
                        rho_protocol::SessionEvent::StartedSessionDefaults(_)
                            if part == Part::Live =>
                        {
                            attachment.saved = true;
                        }
                        rho_protocol::SessionEvent::OptionsChanged { options } => {
                            attachment.options = Some((**options).clone());
                        }
                        _ => {}
                    }
                    let mapped = attachment.events.map(event, origin.map(|origin| *origin));
                    views.extend(match notification.as_deref() {
                        Some(info) if info.subject == NotificationSubject::ProjectHooks => {
                            mapped.into_iter().map(DaemonView::hooks_off).collect()
                        }
                        Some(info) if fits_its_title(info) => {
                            mapped.into_iter().map(DaemonView::on_one_line).collect()
                        }
                        _ => mapped,
                    });
                    if let Part::Replayed { left: 0, .. } = part {
                        views.extend(attachment.events.finish_attachment());
                    }
                }
                Some(Routed::Detached(DetachReason::Lagged)) => {
                    let daemon = Arc::clone(&self.daemon);
                    let params = reattach_params(attachment, &self.launch);
                    attachment.follow = Follow::Reattaching(Box::pin(async move {
                        // Lagged ends the subscription, not the connection.
                        // A lost connection never sends prompts or answers on
                        // a new unseen attachment.
                        let link = daemon.current().await.context(LOST)?;
                        let answer = link.ask::<SessionAttachQueried>(&params).await?;
                        Ok(Reattached {
                            answer,
                            relinked: None,
                        })
                    }));
                    return;
                }
                Some(Routed::Detached(DetachReason::Restarting)) => {
                    views.push(DaemonView::DeliveredSteersSaved);
                    views.push(DaemonView::Status(RECONNECTING.into()));
                    // Its connection closes next, and a read that fails
                    // counts as loaded: the reattach reads them again.
                    attachment.tool_source_watch = None;
                    // The connection the session is attached on, taken
                    // now: the daemon closes it next.
                    let old = match self.target.send_replace(Target::Reconnecting) {
                        Target::Attached { link, .. } => Some(link),
                        Target::Unopened | Target::Reconnecting | Target::Ended => None,
                    };
                    let relink = Relink::of(
                        &self.daemon,
                        attachment,
                        &self.launch,
                        self.requests.as_ref(),
                    );
                    attachment.follow = Follow::Reattaching(Box::pin(async move {
                        tokio::time::timeout(DAEMON_RESTART_TIMEOUT, relink.run(old))
                            .await
                            .map_err(|_| {
                                anyhow::anyhow!(
                                    "the rho daemon did not answer within \
                                         DAEMON_RESTART_TIMEOUT ({DAEMON_RESTART_TIMEOUT:?}) \
                                         of restarting"
                                )
                            })?
                    }));
                    return;
                }
                Some(Routed::Detached(reason)) => {
                    // Nothing of a deleted session is left to resume.
                    attachment.keeps_file &= reason != DetachReason::Deleted;
                    if reason == DetachReason::DaemonStopping {
                        views.push(DaemonView::DeliveredSteersSaved);
                    }
                    views.extend(self.unfollow(EndedLink::detached(reason)));
                    return;
                }
                // The route outlives the connection only until the
                // router hands it `Lost`.
                Some(Routed::Lost) | None => {
                    views.extend(self.unfollow(EndedLink::lost()));
                    return;
                }
            }
            match attachment.routed.try_recv() {
                Ok(routed) => next = Some(routed),
                // Empty, or closed, which the next call reads as lost.
                Err(_) => return,
            }
        }
    }

    /// The connection this session is attached on. A new connection
    /// would not carry the attachment, so what is sent on it would run
    /// unseen: a turn, or a steer the TUI then also puts back
    /// in the message box once it reads the connection's loss.
    fn live_link(&self) -> anyhow::Result<Arc<Link>> {
        if let Some(why) = self.why_ended() {
            anyhow::bail!(why);
        }
        match &*self.target.borrow() {
            Target::Attached { link, .. } if link.is_alive() => Ok(Arc::clone(link)),
            Target::Unopened => anyhow::bail!(NOT_OPENED),
            Target::Attached { .. } | Target::Reconnecting | Target::Ended => {
                anyhow::bail!(LOST)
            }
        }
    }

    /// The connection requests about the daemon rather than the session
    /// go on: the attached one, or before the session opened, the
    /// daemon's, connecting again when it closed.
    pub(super) async fn connected_link(&self) -> anyhow::Result<Arc<Link>> {
        if matches!(*self.target.borrow(), Target::Unopened) {
            return Ok(self.daemon.reach().await?);
        }
        self.live_link()
    }

    /// Starts a turn of `content` in the opened session, or, for a person's
    /// while another client's turn is under way, has it wait in the session's
    /// queue. Once this returns, the views of what the daemon sent before it
    /// answered, such as the turn's start, are waiting for
    /// [`Self::take_views`], and the session is saved: the daemon answers
    /// once the turn, or the queue, saved the prompt.
    pub(in crate::tui) async fn prompt(
        &mut self,
        content: Vec<ContentBlock>,
        author: rho_protocol::PromptAuthor,
        persistent: super::persistent_command::PromptMode,
    ) -> anyhow::Result<()> {
        // The app opens a new session first (`ensure_daemon_session`), so a
        // failure reads as the open's own.
        if self.is_draft() {
            anyhow::bail!(NOT_OPENED);
        }
        let pinned = if persistent.requires_confirmation() {
            let link = self.live_link()?;
            let fence = self
                .requests
                .as_ref()
                .expect("attached session has requests")
                .fence()?;
            self.await_answer(fence).await?;
            Some(link)
        } else {
            None
        };
        self.catch_up().await;
        // A reset can arrive in pieces. Do not submit against the old
        // selection until the daemon confirms it or finishes without it.
        while let Following::Attached(attachment) = &mut self.following {
            if !attachment.events.awaiting_persistent {
                break;
            }
            anyhow::ensure!(matches!(attachment.follow, Follow::Live), LOST);
            let routed = attachment.routed.recv().await;
            let mut views = Vec::new();
            self.read(routed, &mut views);
            self.pending.extend(views);
        }
        persistent.check(&self.pending)?;
        self.send_prompt(content, author, pinned).await
    }

    /// Attaches again first after a restart the TUI has not caught up with
    /// yet, so a prompt reaches the restarted daemon.
    async fn catch_up(&mut self) {
        let mut views = self.take_views();
        views.extend(self.finish_reattach().await.unwrap_or_default());
        self.pending.extend(views);
    }

    /// Sends a prompt of `content`, on `pinned` alone if there is one, and
    /// waits until the daemon has it.
    async fn send_prompt(
        &mut self,
        content: Vec<ContentBlock>,
        author: rho_protocol::PromptAuthor,
        pinned: Option<Arc<Link>>,
    ) -> anyhow::Result<()> {
        self.live_link()?;
        let (key, resent) = self.prompt_key(&content);
        let sent = self
            .requests
            .as_ref()
            .expect("attached session has requests")
            .prompt(content.clone(), author, key.clone(), pinned);
        // The requests queue sends it under one idempotency key, again
        // on the restarted daemon when this one refused it as stopping,
        // which may be after its turn already saved the prompt: the
        // daemon runs it once.
        let answer = match sent {
            Ok(answer) => self.await_answer(answer).await,
            Err(error) => Err(error),
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                if resent || may_have_saved(&error) {
                    self.unconfirmed = Some(Unconfirmed { content, key });
                }
                return Err(error);
            }
        };
        if let Following::Attached(attachment) = &mut self.following {
            attachment.saved = true;
        }
        // Its turn began the first time: this send ran nothing.
        if resent && answer.sent_again && !answer.queued {
            return Err(AlreadySent.into());
        }
        Ok(())
    }

    /// Waits for a prompt's `answer` while reading what the daemon sends
    /// the session meanwhile, into `pending`: the prompt may queue behind
    /// a change that waits for the session to reattach after a restart,
    /// which only reading the session's detach brings about.
    async fn await_answer<T>(
        &mut self,
        mut answer: oneshot::Receiver<anyhow::Result<T>>,
    ) -> anyhow::Result<T> {
        loop {
            let Following::Attached(attachment) = &mut self.following else {
                return answer.await.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
            };
            match &attachment.follow {
                Follow::Stopped(_) | Follow::Ended(_) => {
                    return answer.await.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
                }
                Follow::Reattaching(_) => tokio::select! {
                    biased;
                    sent = &mut answer => {
                        return sent.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
                    }
                    views = self.finish_reattach() => {
                        self.pending.extend(views.unwrap_or_default());
                    }
                },
                Follow::Live => tokio::select! {
                    biased;
                    sent = &mut answer => {
                        return sent.unwrap_or_else(|_| Err(anyhow::anyhow!(LOST)));
                    }
                    routed = attachment.routed.recv() => {
                        let mut views = Vec::new();
                        self.read(routed, &mut views);
                        self.pending.extend(views);
                    }
                },
            }
        }
    }

    /// The session's id, saved or not, once the daemon opened it.
    pub(in crate::tui) fn id(&self) -> Option<&str> {
        self.attachment().map(|attachment| attachment.id.as_str())
    }

    /// The opened session's id, for requests that need one: the turn's
    /// and its input requests', which only an opened session has.
    fn opened_id(&self) -> anyhow::Result<SessionId> {
        self.attachment()
            .map(|attachment| attachment.id.clone())
            .context(NOT_OPENED)
    }
}

/// The params that attach `attachment` again after its cursor, with
/// `launch`'s setup.
fn reattach_params(attachment: &Attachment, launch: &DaemonLaunch) -> SessionAttachQuery {
    SessionAttachQuery::new(SessionAttachParams {
        session: attachment.id.clone(),
        after: attachment.position.cursor().cloned(),
        environment: ClientEnvironment::of_this_process(),
        setup: launch.setup.clone(),
    })
}

/// What the followed session's attachment brought next.
enum Next {
    /// What the router handed it; `None` is a closed route.
    Routed(Option<Routed>),
    /// Its tool sources loaded.
    ToolSourcesLoaded,
    /// A daemon runs again, and answered the attach so.
    Back(Box<anyhow::Result<Reattached>>),
}

/// The next of what the followed session's attachment brings: what the
/// router hands it, its tool sources loading, or its daemon running again.
/// Never before the session opened, nor once it ended for good. Cancel-safe.
async fn next_of(following: &mut Following) -> Next {
    let Following::Attached(attachment) = following else {
        return std::future::pending().await;
    };
    match &mut attachment.follow {
        Follow::Live | Follow::Reattaching(_) => {}
        Follow::Stopped(stopped) => return Next::Back(Box::new(stopped.back().await)),
        Follow::Ended(_) => return std::future::pending().await,
    }
    tokio::select! {
        biased;
        routed = attachment.routed.recv() => Next::Routed(routed),
        () = tool_sources::loaded(&mut attachment.tool_source_watch) => {
            attachment.tool_sources = ToolSources::Loaded;
            Next::ToolSourcesLoaded
        }
    }
}

/// The next view a request's answer makes. Cancel-safe.
async fn next_request_view(requests: &mut Option<DaemonRequests>) -> Option<DaemonView> {
    match requests {
        Some(requests) => requests.views.recv().await,
        None => std::future::pending().await,
    }
}

/// Starts the replay `answer` begins and returns the views it makes. A
/// tail keeps message/card state, but open prompts are rebuilt from the
/// attach snapshot and replay, just as for a reset. `launch` is the switch
/// the launch asked for, shown once the replay ends, as are the hooks the
/// session runs without.
fn begin_replay(
    events: &mut DaemonEvents,
    answer: &SessionAttachAnswer,
    launch: Option<LaunchSwitch>,
) -> Vec<DaemonView> {
    let response = &answer.response;
    let mut views = vec![events.replay(response.replay)];
    events.missing_hooks = answer.missing.clone();
    if response.replay == rho_protocol::Replay::Reset {
        events.awaiting_persistent = true;
    }
    views.push(DaemonView::Options(Box::new(response.options.clone())));
    if let Some(title) = &response.title {
        views.push(DaemonView::Title(title.clone()));
    }
    views.push(DaemonView::Background(BackgroundUpdate::Work(
        response.background.clone(),
    )));
    views.push(DaemonView::Queue(answer.queue.clone().unwrap_or_default()));
    let turn_since = response
        .turn_elapsed_ms
        .and_then(|elapsed| Instant::now().checked_sub(Duration::from_millis(elapsed)));
    events.attached(
        response.inputs.clone(),
        response.state,
        response.turn.clone(),
        turn_since,
        launch,
    );
    if response.replay_events == 0 {
        views.extend(events.finish_attachment());
    }
    views
}
