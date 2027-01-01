use crate::tui::daemon_failure::ask_on;
use std::num::NonZeroU32;

use rho_protocol::{
    methods::{RuntimeList, SessionConfigure, SessionList, SessionStartedInherit},
    ClientEnvironment, RuntimeListParams, SessionChange, SessionConfigureParams, SessionListParams,
    SessionStartedInheritParams,
};
use tokio::sync::watch;

use super::{Edit, Lookup, Update};
use crate::tui::daemon_requests::{on_attachment, Target, LOST};

/// The daemon's largest page of sessions.
const PAGE: u32 = 1000;

impl Edit {
    // The control queue bypasses ordinary configuration: an earlier model
    // switch can be waiting for the turn (even for an approval) to finish.
    pub(in crate::tui) async fn send(
        self,
        target: &mut watch::Receiver<Target>,
    ) -> Result<(), String> {
        let answer = on_attachment(target, |link, session| {
            let edit = self.clone();
            async move {
                let change = match edit {
                    Self::Model {
                        runtime: None,
                        model,
                    } => SessionChange::StartedSessionModel { model },
                    Self::Model {
                        runtime: Some(runtime),
                        model,
                    } => SessionChange::StartedSessionRuntime { runtime, model },
                    Self::Reasoning(level) => SessionChange::StartedSessionReasoning { level },
                    Self::Mode(mode) => SessionChange::StartedSessionPermissionMode { mode },
                    Self::Inherit => {
                        return ask_on::<SessionStartedInherit>(
                            &link,
                            &SessionStartedInheritParams { session },
                        )
                        .await
                        .map(|_| ())
                    }
                };
                ask_on::<SessionConfigure>(&link, &SessionConfigureParams { session, change })
                    .await
                    .map(|_| ())
            }
        })
        .await;
        let (link, result) = answer.ok_or_else(|| LOST.to_owned())?;
        link.fence().await;
        result.map_err(|error| error.to_string())
    }
}

impl Lookup {
    pub(in crate::tui) async fn read(self, target: &mut watch::Receiver<Target>) -> Update {
        match self {
            Self::Title(id) => {
                let result = on_attachment(target, |link, _| {
                    let id = id.clone();
                    async move {
                        let mut params = SessionListParams {
                            cwd: None,
                            cursor: None,
                            limit: NonZeroU32::new(PAGE),
                        };
                        loop {
                            let page = ask_on::<SessionList>(&link, &params).await?;
                            if let Some(found) = page.sessions.into_iter().find(|s| s.session == id)
                            {
                                return Ok(found.title.filter(|s| !s.trim().is_empty()));
                            }
                            let Some(cursor) = page.next_cursor else {
                                return Ok(None);
                            };
                            params.cursor = Some(cursor);
                        }
                    }
                })
                .await;
                Update::Title(id, result.and_then(|(_, answer)| answer.ok()).flatten())
            }
            Self::OpenRuntimes | Self::Runtimes => {
                let mut opening = matches!(self, Self::OpenRuntimes);
                let result = on_attachment(target, |link, _| {
                    let mut params = RuntimeListParams::new(ClientEnvironment::of_this_process());
                    params.refresh_path = std::mem::take(&mut opening);
                    async move { ask_on::<RuntimeList>(&link, &params).await }
                })
                .await;
                Update::Runtimes(match result {
                    Some((_, answer)) => {
                        answer.map(|list| list.runtimes).map_err(|e| e.to_string())
                    }
                    None => Err(LOST.to_owned()),
                })
            }
        }
    }
}
