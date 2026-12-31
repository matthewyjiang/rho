//! Attaching a session again on a new connection once the daemon
//! restarted, or runs again after it stopped: what the reattach asks for and
//! what it comes back with.

use crate::tui::daemon_failure::{ask_on, reach, reach_running};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use rho_protocol::{
    methods::SessionAttachQueried, ClientEnvironment, ErrorCode, ModelOptions, ModelRef,
    SessionAttachAnswer, SessionAttachParams, SessionAttachQuery, SessionChange, SessionId,
    SessionNewParams, SessionOptions, SetupModel,
};
use rho_sdk::CancellationToken;
use tokio::sync::mpsc;

use super::{
    initial_settings::{carry, changes_between, open_new, ModelChange, Refused},
    reattach_params,
    tool_sources::ToolSources,
    Attachment, DaemonSettings,
};
use crate::tui::{
    daemon_failure::DaemonFailure,
    daemon_launch::DaemonLaunch,
    daemon_requests::DaemonRequests,
    daemon_settings_read::{load_settings, route_settings},
};
use rho_daemon_link::daemon_client::{Daemon, Link, Routed, SettingsChange};

/// How often a session whose daemon stopped looks for one that runs.
//
// A person who started the daemon sees the session back at once. The whole
// idle TUI took 14 ms of CPU over 20 s of looking, debug build.
const LOOK: Duration = Duration::from_millis(500);

pub(super) type Reattach = Pin<Box<dyn Future<Output = anyhow::Result<Reattached>> + Send>>;

/// What a reattach came back with.
pub(super) struct Reattached {
    pub(super) answer: SessionAttachAnswer,
    /// After the daemon restarted: where the session attached again.
    pub(super) relinked: Option<Relinked>,
}

/// The session's attachment after the daemon restarted.
pub(super) struct Relinked {
    /// The connection it attached on.
    pub(super) link: Arc<Link>,
    /// The route its events now arrive on.
    pub(super) routed: mpsc::UnboundedReceiver<Routed>,
    /// The session's id: a new one when the old one had saved nothing.
    pub(super) session: SessionId,
    /// The settings, read again: the restarted daemon knows neither
    /// this connection's subscription nor the TUI's registration.
    pub(super) settings_changes: mpsc::UnboundedReceiver<SettingsChange>,
    pub(super) settings: anyhow::Result<DaemonSettings>,
    /// Whether the session's MCP servers connect, read again: the
    /// restarted daemon starts them again.
    pub(super) tool_sources: ToolSources,
    /// Why a new session in the old one's place does not run on the old
    /// one's model, for the person to read before they prompt it.
    pub(super) lost_model: Option<String>,
}

/// What brings a session back whose daemon is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Until {
    /// A daemon that runs, or the person wanting one.
    Runs,
    /// Only the person wanting it: a daemon runs, and refused the session.
    Wanted,
}

/// Whether `error`, why a session could not attach again, is a running
/// daemon's answer, which it would give again, rather than one gone.
pub(super) fn refused(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<DaemonFailure>()
        .is_some_and(DaemonFailure::is_final)
}

/// Attaching a session again once the daemon restarted.
pub(super) struct Relink {
    pub(super) daemon: Arc<Daemon>,
    /// The attach, after the session's cursor.
    pub(super) params: SessionAttachQuery,
    /// What opened the session, when it had saved nothing yet, and
    /// the options it ran with, which a new session in its place takes.
    pub(super) opened: Option<(SessionNewParams, Option<SessionOptions>)>,
}

impl Relink {
    /// Attaches `attachment` again with `launch`'s setup; `requests` says
    /// whether a change saved it.
    pub(super) fn of(
        daemon: &Arc<Daemon>,
        attachment: &Attachment,
        launch: &DaemonLaunch,
        requests: Option<&DaemonRequests>,
    ) -> Self {
        Self {
            daemon: Arc::clone(daemon),
            params: reattach_params(attachment, launch),
            // Only a session that saved nothing can be missing from the
            // restarted daemon.
            opened: attachment
                .opened
                .clone()
                .filter(|_| !attachment.is_saved(requests))
                .map(|opened| (opened, attachment.options.clone())),
        }
    }

    /// Waits for `old`, the connection the daemon detached the session
    /// on, to close, then attaches on the next one, which waits for the
    /// restarted daemon.
    pub(super) async fn run(self, old: Option<Arc<Link>>) -> anyhow::Result<Reattached> {
        if let Some(old) = old {
            old.closed().await;
        }
        // A daemon that failed to come back resets the connections that
        // waited for it; the second try starts a new daemon.
        let link = match reach(&self.daemon).await {
            Ok(link) => link,
            Err(_) => reach(&self.daemon).await?,
        };
        self.attach_on(link).await
    }

    /// Waits as `until` says, however long that takes, then attaches on the
    /// daemon that runs. Never starts one until `wanted`; then it does, and
    /// whatever fails is the error. Before, only a daemon's refusal is: one
    /// that went away again is waited for once more.
    pub(super) async fn run_once_running(
        self,
        old: Option<Arc<Link>>,
        until: Until,
        wanted: CancellationToken,
    ) -> anyhow::Result<Reattached> {
        if until == Until::Wanted {
            wanted.cancelled().await;
        } else if let Some(old) = old {
            old.closed().await;
        }
        loop {
            let starts = wanted.is_cancelled();
            let link = if starts {
                reach(&self.daemon).await
            } else {
                reach_running(&self.daemon).await
            };
            let reattached = match link {
                Ok(link) => self.attach_on(link).await,
                Err(error) => Err(error.into()),
            };
            match reattached {
                Err(error) if !starts && !refused(&error) => {}
                reattached => return reattached,
            }
            tokio::select! {
                () = wanted.cancelled() => {}
                () = tokio::time::sleep(LOOK) => {}
            }
        }
    }

    /// Attaches on `link`. The router of an earlier connection has handed
    /// the session's old route `Lost` by now, so the new route is `link`'s.
    async fn attach_on(&self, link: Arc<Link>) -> anyhow::Result<Reattached> {
        let Self {
            daemon,
            params,
            opened,
        } = self;
        let id = &params.params.session;
        let routed = daemon.route_channel(id);
        let settings_changes = route_settings(daemon);
        let settings = load_settings(&link).await;
        match ask_on::<SessionAttachQueried>(&link, params).await {
            Ok(answer) => Ok(Reattached {
                answer,
                relinked: Some(Relinked {
                    tool_sources: ToolSources::read(&link, id).await,
                    link,
                    routed,
                    session: id.clone(),
                    settings_changes,
                    settings,
                    lost_model: None,
                }),
            }),
            Err(error) => match opened.clone() {
                Some((mut opened, carried))
                    if error.error_code() == Some(ErrorCode::SessionNotFound) =>
                {
                    daemon.unroute(id);
                    opened.environment = ClientEnvironment::of_this_process();
                    let model = carried.as_ref().map(|carried| {
                        SetupModel::new(carried.model.current.clone())
                            .with_auth(carried.model.auth.clone())
                    });
                    let mut created = open_new(&link, &mut opened, model.clone()).await;
                    // The model it first opened on may be gone or broken by
                    // now, or not the one it ran on since: the config's
                    // then, which the session's own is switched to below.
                    if let Err(refused) = &created {
                        if opened.setup.model.is_some()
                            && matches!(
                                refused.error_code(),
                                Some(ErrorCode::InvalidParams | ErrorCode::SessionOpenFailed)
                            )
                        {
                            opened.setup.model = None;
                            created = open_new(&link, &mut opened, model).await;
                        }
                    }
                    let created = created?;
                    let session = created.session;
                    // The settings the person changed carry over; one the
                    // restarted daemon refuses keeps its default.
                    let changes = carried
                        .map(|carried| {
                            changes_between(&created.options, &carried, ModelChange::Setup)
                        })
                        .unwrap_or_default();
                    let refused = carry(&link, &session, changes).await;
                    let lost_model = lost_model(&refused, &created.options.model);
                    let routed = daemon.route_channel(&session);
                    let attach = SessionAttachQuery::new(SessionAttachParams {
                        session: session.clone(),
                        after: None,
                        ..params.params.clone()
                    });
                    let answer = ask_on::<SessionAttachQueried>(&link, &attach).await?;
                    Ok(Reattached {
                        answer,
                        relinked: Some(Relinked {
                            tool_sources: ToolSources::read(&link, &session).await,
                            link,
                            routed,
                            session,
                            settings_changes,
                            settings,
                            lost_model,
                        }),
                    })
                }
                _ => Err(error.into()),
            },
        }
    }
}

/// Why a session opened on `runs_on` could not take the model it was to
/// keep, if that is among the changes it `refused`.
fn lost_model(refused: &[Refused], runs_on: &ModelOptions) -> Option<String> {
    refused.iter().find_map(|refused| {
        let SessionChange::Model { model, auth, .. } = &refused.change else {
            return None;
        };
        let named = |model: &ModelRef| format!("{}/{}", model.provider, model.model);
        let (mut lost, mut instead) = (named(model), named(&runs_on.current));
        // Only the auth changes then, which the model alone would not say.
        if let Some(auth) = auth.as_ref().filter(|_| *model == runs_on.current) {
            lost = format!("{lost} on the auth {auth}");
            instead = format!("{instead} on the auth {}", runs_on.auth);
        }
        Some(format!(
            "could not keep {lost}, so this session runs on {instead}: {}",
            refused.error
        ))
    })
}

#[cfg(test)]
#[path = "relink_tests.rs"]
mod tests;
