//! What a loaded session opens with, from its engine: the watchers and
//! views Rho's own loop has, and the feed, which for Rho's loop holds the
//! conversation its file saved and how its job's last turn ended.

use std::path::Path;

use super::{
    acp_background,
    acp_turns::AcpTurns,
    background::SessionBackground,
    cache_warm::KeepWarm,
    child_inputs::ChildInputs,
    commands_refresh::CommandListing,
    engine::Engine,
    feed::Feed,
    idle_wake::IdleWatch,
    options,
    peer_links::PeerLinks,
    peer_wake::PeerWake,
    prompt_keys::PromptKeys,
    self_questions::OwnQuestions,
    t3_wake::{T3Wake, WakeDir},
    JobRecord, LoadedSession,
};
use crate::app::daemon_host::wire::state_event;
use rho_sessions::app::served_tools::ServedTools;
use rho_sessions::{
    app::{
        session_commands::CommandScope,
        session_events::{LiveEvents, ReplayTools, SavedTurn},
        session_mcp::SessionMcp,
        session_options::{CommandMenu, DAEMON_COMMANDS},
        session_runtime::{SavedHistory, SessionHandle, SessionRuntime},
    },
    config::Config,
    session::tree::DisplayRows,
};

/// A live save may have no cursor after an open failed. Its surfaces and
/// queued actions still belong to the running session, not a fresh branch.
pub(super) fn saved_suffix(
    session: &LoadedSession,
    runtime: &SessionRuntime,
) -> anyhow::Result<Option<SavedTurn>> {
    let Some(saved) = runtime.saved_history() else {
        return Ok(None);
    };
    let after = session.live().replayed_through();
    rho_daemon_records::in_place(|| {
        let rows = saved.replay_suffix(after.as_ref())?;
        let replay = ReplayTools::new(saved.tools());
        Ok(session
            .live()
            .replay_saved(&rows, saved.cwd(), saved.tools(), &replay))
    })
}

/// Only opening and rewinding start with an empty surface host. A later
/// group can close an earlier call, so publish only a complete branch.
fn branch_replay(
    saved: &SavedHistory<'_>,
    mut capture: impl FnMut(&DisplayRows, &ReplayTools) -> Option<SavedTurn>,
) -> anyhow::Result<Vec<SavedTurn>> {
    rho_daemon_records::in_place(|| {
        let replay = ReplayTools::new(saved.tools());
        let mut turns = Vec::new();
        for rows in saved.replay_groups()? {
            turns.extend(capture(&rows?, &replay));
        }
        Ok(turns)
    })
    .inspect_err(|_| {
        if let Some(surfaces) = saved.tools().surfaces() {
            surfaces.reset();
        }
    })
}

pub(super) fn replay_selected_branch(
    session: &LoadedSession,
    runtime: &SessionRuntime,
) -> anyhow::Result<Vec<SavedTurn>> {
    let Some(saved) = runtime.saved_history() else {
        return Ok(Vec::new());
    };
    branch_replay(&saved, |rows, replay| {
        session
            .live()
            .replay_saved(rows, saved.cwd(), saved.tools(), replay)
    })
    .inspect_err(|_| session.live().forget_replayed())
}

fn seed_rows(saved: &SavedHistory<'_>, live: &mut LiveEvents, feed: &Feed) -> anyhow::Result<bool> {
    let turns = branch_replay(saved, |rows, replay| {
        live.replay_saved(rows, saved.cwd(), saved.tools(), replay)
    })
    .inspect_err(|_| live.forget_replayed())?;
    let any = !turns.is_empty();
    for turn in turns {
        feed.end_turn(turn);
    }
    Ok(any)
}

/// The feed of a session opened as `runtime` with `config`, whose turns are
/// recorded on `job`, the mapper that replayed it, and the keyed prompts its
/// saved rows and job name: the feed begins with the conversation the
/// session has saved and how the job's last turn ended, which a new session
/// has neither of, so a client attaching to a reopened session learns that
/// end (#1661).
pub(super) fn opening_feed(
    job: &JobRecord,
    runtime: &SessionRuntime,
    config: &Config,
    auths: &[String],
    menu: &CommandMenu,
) -> (Feed, LiveEvents, PromptKeys) {
    let mut live = LiveEvents::new(
        runtime.workspace_root(),
        runtime.tools(),
        runtime.configured_context_window(),
    );
    // Titles are not saved with the transcript, so the feed starts with the
    // one the session's file has.
    let last = job.moved();
    let feed = Feed::new(
        (&last.state).into(),
        last.turn.clone(),
        runtime.stored_title(),
        options::daemon_options(runtime, config, auths, menu),
        runtime.agent_id().to_string(),
    );
    feed.seed_persistent_reasoning(runtime.persistent_reasoning());
    let saved = runtime.saved_history();
    let saved_keys = saved.as_ref().map_or_else(Vec::new, |saved| {
        saved.message_keys().unwrap_or_else(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::opening",
                job = %job.id,
                error = format!("{error:#}"),
                "could not read the session's saved message keys; a prompt sent again with the key of a saved message starts a turn"
            );
            Vec::new()
        })
    });
    let keys = PromptKeys::loaded(job, &saved_keys);
    if saved.is_some_and(|saved| {
        seed_rows(&saved, &mut live, &feed).unwrap_or_else(|error| {
            tracing::warn!(job=%job.id,%error,"could not read saved rows");
            false
        })
    }) {
        feed.seed_usage(&live.context_usage(
            runtime.configured_context_window(),
            runtime.context_estimate(),
        ));
    }
    // An outcome is recorded with the turn it is of.
    // NEXT_MAJOR(rho-protocol): stop replaying SessionEvent::TurnEnded for a saved turn, whose end SessionEvent::PastTurnEnd tells; it is there for clients that do not know that event.
    if let (Some(outcome), Some(turn)) = (job.outcome.clone(), last.turn.clone()) {
        feed.publish([
            rho_protocol::SessionEvent::TurnEnded { turn, outcome },
            state_event(&last),
        ]);
    }
    (feed, live, keys)
}

/// What a loaded session takes from its engine as it opens: the watchers
/// and views Rho's loop has, which a session an agent runs has none of,
/// and its opening feed.
pub(super) struct EngineParts {
    pub(super) wake: Option<tokio::sync::Mutex<T3Wake>>,
    pub(super) idle_wake: Option<IdleWatch>,
    pub(super) cache_warm: Option<KeepWarm>,
    pub(super) peer_wake: PeerWake,
    pub(super) child_inputs: Option<ChildInputs>,
    pub(super) own_questions: Option<OwnQuestions>,
    pub(super) handle: SessionHandle,
    pub(super) live: LiveEvents,
    pub(super) mcp: SessionMcp,
    /// What the session's command menu is listed again from, for a session
    /// of Rho's loop.
    pub(super) command_menu: Option<CommandListing>,
    pub(super) background: SessionBackground,
    pub(super) feed: Feed,
    pub(super) keys: PromptKeys,
    pub(super) engine: Engine,
}

impl EngineParts {
    /// Rho's loop running the session: its watchers and views, and its
    /// opening feed, its turns recorded on `job`.
    pub(super) fn rho(
        mut runtime: Box<SessionRuntime>,
        job: &JobRecord,
        config: &Config,
        auths: &[String],
        wakes: &WakeDir,
    ) -> Self {
        let menu = command_menu(&runtime, config);
        let (feed, live, keys) = opening_feed(job, &runtime, config, auths, &menu);
        Self {
            wake: T3Wake::of(&runtime, wakes).map(tokio::sync::Mutex::new),
            idle_wake: IdleWatch::of(&runtime),
            cache_warm: KeepWarm::of(&runtime),
            peer_wake: PeerWake::of(runtime.session_id(), &job.id, &runtime),
            child_inputs: ChildInputs::of(&mut runtime),
            own_questions: OwnQuestions::of(&runtime),
            handle: runtime.handle(),
            live,
            mcp: SessionMcp::of(&runtime),
            command_menu: Some(CommandListing::new(menu)),
            background: SessionBackground::of(&runtime),
            feed,
            keys,
            engine: Engine::Rho(runtime),
        }
    }

    /// An agent of another runtime running the session's turns, recorded on
    /// `job`, under the config at `config_path`: its opening feed, the
    /// background work and subagents' requests of the tools it is served,
    /// the reports and questions it passes up when it reports to its
    /// starter, the idle watcher and the notices of the turns it starts in
    /// other sessions where the daemon wakes it (see `acp_background`), and
    /// none of the other watchers and views of Rho's own loop.
    pub(super) fn acp(mut turns: Box<AcpTurns>, job: &JobRecord, config_path: &Path) -> Self {
        let background = acp_background::background(turns.session_id().to_string(), turns.served());
        let peers = turns.served().and_then(ServedTools::peers).cloned();
        let links = PeerLinks::new(turns.session_id(), &job.id, peers);
        let report = turns.served().and_then(ServedTools::report).cloned();
        // What Rho's loop saved before a handoff moved the session to the
        // agent keeps its keys.
        let saved_keys = turns.saved_keys();
        let job = &turns.journal_saved_prompt(job, &saved_keys);
        let keys = PromptKeys::loaded(job, &saved_keys);
        Self {
            wake: None,
            idle_wake: IdleWatch::for_wait(background.wait()),
            cache_warm: None,
            peer_wake: PeerWake::new(links, report),
            child_inputs: turns.served_mut().and_then(ChildInputs::served),
            own_questions: turns.served().and_then(OwnQuestions::served),
            handle: SessionHandle::without_runtime(),
            live: LiveEvents::without_tools(turns.workspace()),
            mcp: turns.served().map_or_else(
                || SessionMcp::none(config_path.to_path_buf()),
                ServedTools::mcp,
            ),
            // Its agent lists its own commands.
            command_menu: None,
            background,
            feed: turns.opening_feed(job),
            keys,
            engine: Engine::Acp(turns),
        }
    }
}

/// What `runtime`'s command menu is listed again from, with the process
/// config `config`.
pub(super) fn command_menu(runtime: &SessionRuntime, config: &Config) -> CommandMenu {
    let home = rho_other_agents::paths::home_dir();
    CommandMenu::of(
        &CommandScope::of(runtime, home.as_deref(), config),
        DAEMON_COMMANDS,
    )
}
