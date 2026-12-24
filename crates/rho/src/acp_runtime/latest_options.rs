//! The select options of the agent's v1 session, as it last told them.
//!
//! The agent tells all of them each time, in the answers to setup requests
//! and in `config_option_update`s that can come between them. So they are
//! taken in as the dispatch loop reads them, in the order the agent sent
//! them, and setup checks each choice against the latest.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use agent_client_protocol::{
    v1::{
        schema::{
            LoadSessionResponse, NewSessionResponse, ResumeSessionResponse, SessionConfigId,
            SessionConfigOption, SessionNotification, SessionUpdate,
            SetSessionConfigOptionResponse,
        },
        Dispatch,
    },
    Error,
};
use serde_json::Value;
use tokio::sync::watch;

#[derive(Clone)]
pub(super) struct LatestOptions {
    sessions: Arc<Mutex<Sessions>>,
    /// Told on each change.
    changed: watch::Sender<()>,
}

#[derive(Default)]
struct Sessions {
    /// The run's session, once known.
    own: Option<String>,
    /// By session: an agent can speak of others, such as a sub-agent's.
    options: HashMap<String, Vec<SessionConfigOption>>,
}

impl LatestOptions {
    /// `reopening` is the session the run reopens; a new one's id comes
    /// with its answer.
    pub(super) fn new(reopening: Option<&str>) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(Sessions {
                own: reopening.map(str::to_owned),
                options: HashMap::new(),
            })),
            changed: watch::Sender::new(()),
        }
    }

    /// Takes in what `message` tells of them, and says whether it told the
    /// run's session's. Called for every message the connection reads, in
    /// order.
    pub(super) fn hear(&self, message: &Dispatch) -> bool {
        let mut sessions = self.sessions.lock().expect("ACP session options");
        let told = match message {
            // Most updates are none, and can be long.
            Dispatch::Notification(update)
                if update.method() == "session/update"
                    && update.params()["update"]["sessionUpdate"] == "config_option_update" =>
            {
                match serde_json::from_value::<SessionNotification>(update.params().clone()) {
                    Ok(SessionNotification {
                        session_id,
                        update: SessionUpdate::ConfigOptionUpdate(update),
                        ..
                    }) => Some((session_id.to_string(), update.config_options)),
                    _ => None,
                }
            }
            Dispatch::Response(Ok(answer), answered) => {
                let (new, options) = answered_options(answered.method(), answer);
                if new.is_some() {
                    sessions.own = new;
                }
                sessions.own.clone().zip(options)
            }
            Dispatch::Notification(_) | Dispatch::Request(..) | Dispatch::Response(Err(_), _) => {
                None
            }
        };
        let Some((session, options)) = told else {
            return false;
        };
        let own = sessions.own.as_ref() == Some(&session);
        sessions.options.insert(session, options);
        drop(sessions);
        self.changed.send_replace(());
        own
    }

    /// The run's session's, empty while the agent told none.
    pub(super) fn current(&self) -> Vec<SessionConfigOption> {
        self.with_current(<[_]>::to_vec)
    }

    /// [`Self::current`], lent.
    pub(super) fn with_current<T>(&self, read: impl FnOnce(&[SessionConfigOption]) -> T) -> T {
        let sessions = self.sessions.lock().expect("ACP session options");
        let own = sessions.own.as_ref();
        let current = own.and_then(|own| sessions.options.get(own));
        read(current.map(Vec::as_slice).unwrap_or_default())
    }

    /// Waits until the agent offers `id`.
    pub(super) async fn offered(&self, id: &SessionConfigId) -> Result<(), Error> {
        let mut changed = self.changed.subscribe();
        while !self.with_current(|options| options.iter().any(|option| option.id == *id)) {
            changed
                .changed()
                .await
                .map_err(Error::into_internal_error)?;
        }
        Ok(())
    }
}

/// What the answer to `method` tells: the new session's id, and the options.
fn answered_options(
    method: &str,
    answer: &Value,
) -> (Option<String>, Option<Vec<SessionConfigOption>>) {
    match method {
        "session/new" => match serde_json::from_value::<NewSessionResponse>(answer.clone()) {
            Ok(new) => (Some(new.session_id.to_string()), new.config_options),
            Err(_) => (None, None),
        },
        "session/load" => {
            let loaded = serde_json::from_value::<LoadSessionResponse>(answer.clone()).ok();
            (None, loaded.and_then(|loaded| loaded.config_options))
        }
        "session/resume" => {
            let resumed = serde_json::from_value::<ResumeSessionResponse>(answer.clone()).ok();
            (None, resumed.and_then(|resumed| resumed.config_options))
        }
        "session/set_config_option" => {
            let set = serde_json::from_value::<SetSessionConfigOptionResponse>(answer.clone()).ok();
            (None, set.map(|set| set.config_options))
        }
        _ => (None, None),
    }
}
