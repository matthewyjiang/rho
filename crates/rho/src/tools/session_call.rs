//! How the sessions tool and its readers interpret the same arguments and results.

pub(crate) mod answer;
pub(super) mod schema;

pub(super) const REPLY: &str = "reply";

/// What a `sessions` call does, by its arguments: reads saved history, or
/// calls the session-control core. Every reader of a call routes it here,
/// so the tool, its cards, and its session links agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    History(HistoryAction),
    Control(crate::session::command::Action),
    /// The built-in lead replies to what a bot sent it from a channel.
    Reply,
}

/// A call that reads saved history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryAction {
    /// Searches the index of saved sessions.
    Search,
    /// Reads a passage a search found: a `read` with an `anchor`.
    Read,
    /// Reads back a tool result compaction elided from this session.
    Recall,
}

impl Route {
    /// The route of a call with `arguments`: its `action`, and for a
    /// `read`, whether it names an `anchor`. A `null` anchor counts as
    /// absent, as every `null` argument does (see the tool parser).
    pub(crate) fn of(arguments: &serde_json::Value) -> Option<Self> {
        use crate::session::command::Action as Control;
        let name = arguments.get("action")?.as_str()?;
        let anchored = arguments
            .get("anchor")
            .is_some_and(|anchor| !anchor.is_null());
        Some(match name {
            "quiet_handoff" => Self::Control(Control::Prompt),
            REPLY => Self::Reply,
            "search" => Self::History(HistoryAction::Search),
            "recall" => Self::History(HistoryAction::Recall),
            "read" if anchored => Self::History(HistoryAction::Read),
            name => Self::Control(Control::from_name(name)?),
        })
    }

    /// What the call does to the one session the daemon has that its
    /// result names as `session`: a `new` starts it, and every other
    /// control action but `list` acts on or follows one there before it.
    /// `None` for a call that names no one session: a `list`, and history,
    /// whose `read` names a search handle as `session`.
    fn session_call(self) -> Option<rho_protocol::SessionCall> {
        use crate::session::command::Action as Control;
        match self {
            Self::Control(Control::New) => Some(rho_protocol::SessionCall::Started),
            Self::Control(
                Control::Read
                | Control::Prompt
                | Control::Steer
                | Control::Cancel
                | Control::Wait
                | Control::Answer,
            ) => Some(rho_protocol::SessionCall::Named),
            Self::Control(Control::List) | Self::History(_) | Self::Reply => None,
        }
    }
}

/// What a call with `arguments` does to the one session it names, if it
/// names one (see [`Route::session_call`]).
pub(crate) fn session_call(arguments: &serde_json::Value) -> Option<rho_protocol::SessionCall> {
    Route::of(arguments)?.session_call()
}

/// A call's result `content` read as `T`: its JSON, which a control
/// result follows with a line saying rho will tell the caller when the
/// session's turn ends.
pub(crate) fn result<T: serde::de::DeserializeOwned>(content: &str) -> Option<T> {
    serde_json::Deserializer::from_str(content)
        .into_iter()
        .next()?
        .ok()
}

/// The session a control call's result `content` names.
pub(crate) fn result_session(content: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Named {
        session: String,
    }
    result::<Named>(content).map(|named| named.session)
}
