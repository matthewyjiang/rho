//! Attaching a session again on a new connection once the daemon
//! restarted: what the reattach asks for and what it comes back with.

use std::{future::Future, pin::Pin, sync::Arc};

use rho_protocol::{
    methods::SessionAttach, ClientEnvironment, ErrorCode, SessionAttachParams,
    SessionAttachResponse, SessionChange, SessionId, SessionNewParams, SessionOptions, SetupModel,
};
use tokio::sync::mpsc;

use super::{
    initial_settings::{carry, changes_between, open_new, ModelChange},
    tool_sources::ToolSources,
    DaemonSettings,
};
use crate::{
    app::daemon_client::{Daemon, Link, Routed, SettingsChange},
    tui::daemon_settings_read::{load_settings, route_settings},
};

pub(super) type Reattach = Pin<Box<dyn Future<Output = anyhow::Result<Reattached>> + Send>>;

/// What a reattach came back with.
pub(super) struct Reattached {
    pub(super) response: SessionAttachResponse,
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

/// Attaching a session again once the daemon restarted.
pub(super) struct Relink {
    pub(super) daemon: Arc<Daemon>,
    /// The attach, after the session's cursor.
    pub(super) params: SessionAttachParams,
    /// What opened the session, when it had saved nothing yet, and
    /// the options it ran with, which a new session in its place takes.
    pub(super) opened: Option<(SessionNewParams, Option<SessionOptions>)>,
}

impl Relink {
    /// Waits for `old`, the connection the daemon detached the session
    /// on, to close, then attaches on the next one, which waits for the
    /// restarted daemon. Once the router handed the session's old route
    /// `Lost`, a new route belongs to the next connection.
    pub(super) async fn run(self, old: Option<Arc<Link>>) -> anyhow::Result<Reattached> {
        let Self {
            daemon,
            params,
            opened,
        } = self;
        if let Some(old) = old {
            old.closed().await;
        }
        let routed = daemon.route_channel(&params.session);
        let settings_changes = route_settings(&daemon);
        // A daemon that failed to come back resets the connections that
        // waited for it; the second try starts a new daemon.
        let link = match daemon.link().await {
            Ok(link) => link,
            Err(_) => daemon.link().await?,
        };
        let settings = load_settings(&link).await;
        match link.request::<SessionAttach>(&params).await {
            Ok(response) => Ok(Reattached {
                response,
                relinked: Some(Relinked {
                    tool_sources: ToolSources::read(&link, &params.session).await,
                    link,
                    routed,
                    session: params.session,
                    settings_changes,
                    settings,
                    lost_model: None,
                }),
            }),
            Err(error) => match opened {
                Some((mut opened, carried))
                    if error.error_code() == Some(ErrorCode::SessionNotFound) =>
                {
                    daemon.unroute(&params.session);
                    opened.environment = ClientEnvironment::of_this_process();
                    let model = carried.as_ref().map(|carried| {
                        SetupModel::new(carried.model.current.clone())
                            .with_auth(carried.model.auth.clone())
                    });
                    let created = open_new(&link, &mut opened, model).await?;
                    let session = created.session;
                    // The settings the person changed carry over; one the
                    // restarted daemon refuses keeps its default.
                    let changes = carried
                        .map(|carried| {
                            changes_between(&created.options, &carried, ModelChange::Setup)
                        })
                        .unwrap_or_default();
                    let refused = carry(&link, &session, changes).await;
                    let lost_model = refused.iter().find_map(|refused| match &refused.change {
                        SessionChange::Model { model, .. } => {
                            let runs_on = &created.options.model.current;
                            Some(format!(
                                "could not keep {}/{}, so this session runs on {}/{}: {}",
                                model.provider,
                                model.model,
                                runs_on.provider,
                                runs_on.model,
                                refused.error
                            ))
                        }
                        _ => None,
                    });
                    let routed = daemon.route_channel(&session);
                    let attach = SessionAttachParams {
                        session: session.clone(),
                        after: None,
                        ..params
                    };
                    let response = link.request::<SessionAttach>(&attach).await?;
                    Ok(Reattached {
                        response,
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
