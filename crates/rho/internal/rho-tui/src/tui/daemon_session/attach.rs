//! Connecting to the daemon and attaching to a session on that
//! connection, as the TUI starts to follow one.

use crate::tui::daemon_failure::{ask, reach};
use std::sync::Arc;

use anyhow::Context;
use rho_protocol::{
    methods::SessionAttachQueried, ClientEnvironment, JobState, ModelRef, SessionAttachParams,
    SessionChange, SessionId, SessionNewParams,
};
use tokio::sync::mpsc;

use super::{
    begin_replay,
    follow::Follow,
    initial_settings::{configure_all, Refused},
    tool_sources::{self, ToolSources},
    Attachment, DaemonSession, LOST,
};
use crate::tui::{
    daemon_events::{DaemonEvents, DaemonView},
    daemon_launch::{DaemonLaunch, InitialSettings},
    daemon_options::setting_name,
    daemon_settings_read::route_settings,
    model_switch::{LaunchSwitch, SwitchRequest},
};
use rho_daemon_link::daemon_client::{Daemon, Link, SettingsChange, StreamPosition};
use rho_sessions::app::SettingOrigins;

/// A daemon connection a session is followed on, with its settings
/// changes routed, so a settings read on it
/// ([`load_settings`](crate::tui::daemon_settings_read::load_settings))
/// drops none.
pub(super) struct Connection {
    pub(super) daemon: Arc<Daemon>,
    pub(super) link: Arc<Link>,
    pub(super) settings_changes: mpsc::UnboundedReceiver<SettingsChange>,
}

impl Connection {
    /// A connection of its own, which starts the daemon when none runs.
    pub(super) async fn open() -> anyhow::Result<Self> {
        let daemon = Arc::new(Daemon::for_frontend());
        let link = reach(&daemon)
            .await
            .context("could not reach the rho daemon")?;
        let settings_changes = route_settings(&daemon);
        Ok(Self {
            daemon,
            link,
            settings_changes,
        })
    }
}

/// An attachment just made, and what it leaves to do.
pub(super) struct Attached {
    pub(super) attachment: Attachment,
    /// The connection it attached on.
    pub(super) link: Arc<Link>,
    /// The views its response makes.
    pub(super) views: Vec<DaemonView>,
    /// Launch settings that wait for the turn under way.
    pub(super) queued: Vec<SessionChange>,
}

impl DaemonSession {
    /// Attaches to session `id`, which `opened` opened unless it was
    /// saved, on `daemon`'s connection, and applies `settings`.
    pub(super) async fn attach(
        daemon: &Arc<Daemon>,
        id: SessionId,
        opened: Option<SessionNewParams>,
        launch: &DaemonLaunch,
        settings: InitialSettings,
    ) -> anyhow::Result<Attached> {
        // Routed before the attach, so the replay that follows its
        // response is not dropped.
        let routed = daemon.route_channel(&id);
        let query = launch.attach_query(SessionAttachParams {
            session: id.clone(),
            after: None,
            environment: ClientEnvironment::of_this_process(),
            setup: launch.setup.clone(),
        });
        let mut answer = match ask::<SessionAttachQueried>(daemon, &query).await {
            Ok(answer) => answer,
            Err(error) => {
                daemon.unroute(&id);
                return Err(anyhow::Error::new(error)
                    .context(format!("could not attach to daemon session {id}")));
            }
        };
        let response = &mut answer.response;
        let link = daemon.current().await.context(LOST)?;
        // After the attach, which loads a saved session. The daemon
        // also sends each change's options on the session's stream.
        let at_rest = !matches!(
            response.state,
            JobState::Queued | JobState::Running | JobState::WaitingForInput
        );
        // A change waits for the turn under way, which may wait for
        // this client: those go through the request queue once the
        // session is followed, and a refusal shows as a row.
        let mut queued = Vec::new();
        let mut required = match settings {
            InitialSettings::Kept => Vec::new(),
            InitialSettings::Required(changes) => changes
                .into_iter()
                .map(|change| change.of(&response.options))
                .collect(),
        };
        // Another model for a saved session may hand its conversation off,
        // which the person says yes to first, once its replay shows it; the
        // settings that depend on the model wait with it.
        let launch = match opened {
            None => launch_switch(&mut required, &response.options.model.current),
            Some(_) => None,
        };
        if !at_rest {
            queued = required;
        } else {
            match configure_all(&link, &id, required).await {
                // The session's options are what the changes left, not
                // what the attach answered before them: the chrome shows
                // them, and a `/new` sent before the stream's own report
                // of the changes is read carries them on.
                Ok(Some(changed)) => response.options = changed,
                Ok(None) => {}
                Err(refused) => {
                    let Refused { change, error } = *refused;
                    daemon.unroute(&id);
                    return Err(anyhow::Error::new(error).context(format!(
                        "could not set the session's {}",
                        setting_name(&change)
                    )));
                }
            }
        }
        let tool_sources = ToolSources::read(&link, &id).await;
        let tool_source_watch = tool_sources::Watch::of(tool_sources, &link, &id);
        let mut events = DaemonEvents::of(&id, &answer.response.workspace);
        let views = begin_replay(&mut events, &answer, launch);
        let response = answer.response;
        let attachment = Attachment {
            history: super::history::History::new(answer.earlier),
            position: StreamPosition::attached(&response),
            saved: opened.is_none() || response.title.is_some(),
            keeps_file: !opened.as_ref().is_some_and(|opened| {
                opened
                    .setup
                    .without
                    .contains(&rho_protocol::SessionPart::Saving)
            }),
            id,
            opened,
            workspace: response.workspace,
            routed,
            options: Some(response.options),
            origins: SettingOrigins::default(),
            events,
            follow: Follow::Live,
            tool_sources,
            tool_source_watch,
        };
        Ok(Attached {
            attachment,
            link,
            views,
            queued,
        })
    }
}

/// Takes the launch's change to a model other than `current` out of
/// `required`, with the changes that depend on the model, a reasoning level
/// and fast mode: they wait for the person's answer once the replay shows.
/// The rest, as a permission mode, stay to apply at attach.
fn launch_switch(required: &mut Vec<SessionChange>, current: &ModelRef) -> Option<LaunchSwitch> {
    let (at, request) = required
        .iter()
        .enumerate()
        .find_map(|(at, change)| match change {
            SessionChange::Model { model, auth, .. } if model != current => Some((
                at,
                SwitchRequest {
                    model: model.clone(),
                    auth: auth.clone(),
                },
            )),
            _ => None,
        })?;
    required.remove(at);
    let (rest, kept) = std::mem::take(required).into_iter().partition(|change| {
        matches!(
            change,
            SessionChange::Reasoning { .. } | SessionChange::FastMode { .. }
        )
    });
    *required = kept;
    Some(LaunchSwitch { request, rest })
}

#[cfg(test)]
#[path = "attach_tests.rs"]
mod tests;
