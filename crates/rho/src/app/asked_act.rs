//! What an approval asks to do to a session, in words, for every client that
//! says it: the terminal, `rho attach` and ACP hosts.

use rho_protocol::{SessionControlAction, SessionId};

/// `new session`, `prompt session s-1` or `cancel session s-1`. A request that
/// sends nothing, such as to pause another session's trigger, starts neither a
/// session nor a turn, so it reads `act on session s-1`, or `act on sessions`;
/// its reason says what is done.
pub(crate) fn asked_act(
    action: SessionControlAction,
    session: Option<&SessionId>,
    text: Option<&str>,
) -> String {
    use SessionControlAction::{Answer, New, Prompt, Steer};
    let sends_nothing = text.is_none() && matches!(action, New | Prompt | Steer | Answer);
    match (sends_nothing, session) {
        (true, Some(session)) => format!("act on session {}", session.as_str()),
        (true, None) => "act on sessions".to_owned(),
        (false, Some(session)) => format!("{} session {}", action.as_str(), session.as_str()),
        (false, None) => format!("{} session", action.as_str()),
    }
}
