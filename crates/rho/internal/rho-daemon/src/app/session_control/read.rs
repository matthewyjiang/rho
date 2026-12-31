//! The session-control core's `read` action.

use super::{
    follow::{self, Via},
    router::Routed,
    Caller, ControlError, Holder, ReadParams, ReadResult, SessionControl,
};

impl SessionControl {
    /// A window of the session's transcript as text, its turn in progress
    /// included.
    pub(super) async fn read(
        &self,
        caller: &Caller,
        at: &Routed,
        params: ReadParams,
    ) -> Result<ReadResult, ControlError> {
        let mut window = params.window()?;
        let reached = self.reached(&at.target)?;
        let mut transcript = follow::transcript(Via::of(&reached), &at.session).await?;
        if let Holder::Token(_) = &caller.grant.holder {
            // It can neither search nor attach, so has them from nowhere else.
            transcript.leave_out_posts();
        }
        if let Some(from) = &params.from {
            window.start = transcript.start_of(from).ok_or_else(|| {
                ControlError::Invalid(format!(
                    "session {} shows no message `{from}`; read it without `from`",
                    at.shown()
                ))
            })?;
        }
        let is_channels = reached
            .jobs_of([at.session.clone()])
            .await?
            .iter()
            .any(|job| job.session.as_ref() == Some(&at.session) && job.bot_channel.is_some());
        Ok(ReadResult {
            note: is_channels.then(|| rho_sessions::session::search::CHANNEL_NOTE.to_owned()),
            ..ReadResult::window(at.shown(), &transcript.text(), window)
        })
    }
}
