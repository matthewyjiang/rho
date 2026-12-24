//! Context a host adds to a session between its turns: text the model
//! reads from its next turn on, saved with a row that shows what was added.
//! So is a prompt whose turn could not run it.

use rho_protocol::MessageOrigin;
use rho_sdk::{
    model::{Message, MessageTime},
    UserInput,
};

use super::{origin_stamp::stamp_origin, InsertedMessage, SessionRuntime};
use crate::session::tree::MessageKey;

impl SessionRuntime {
    /// Adds `model` to the model's context and saves it as a user row that
    /// reads `display`, under `display_key` when given (see
    /// [`Self::save_prompt_rows`]), returning that row followed by
    /// `following` as saved. A failed save rolls the context back, so the
    /// live session never holds history its file lacks. No SDK run happens
    /// here, so no turn checkpoint is involved.
    pub(crate) fn append_context<const N: usize>(
        &mut self,
        model: String,
        display: Message,
        display_key: Option<MessageKey>,
        following: [Message; N],
    ) -> anyhow::Result<(InsertedMessage, [InsertedMessage; N])> {
        let model = Message::user_text(model);
        self.append_user(model, display, /*origin*/ None, display_key, following)
    }

    /// Saves `prompt`, which `origin` wrote when the person did not, under
    /// `key`, for a turn that ends before it could run it. The next turn's
    /// model reads it as one sent before that turn's own, as it was typed: no
    /// command in it runs, and the context sent with it is dropped.
    pub(crate) fn keep_prompt(
        &mut self,
        prompt: &UserInput,
        origin: Option<MessageOrigin>,
        key: Option<MessageKey>,
    ) -> anyhow::Result<()> {
        let model = stamp_origin(prompt.clone(), origin.as_ref()).stamped(MessageTime::now());
        let [model, display] = [&model, prompt].map(|input| Message::User(input.blocks().into()));
        self.append_user(model, display, origin, key, [])?;
        Ok(())
    }

    fn append_user<const N: usize>(
        &mut self,
        model: Message,
        display: Message,
        origin: Option<MessageOrigin>,
        key: Option<MessageKey>,
        following: [Message; N],
    ) -> anyhow::Result<(InsertedMessage, [InsertedMessage; N])> {
        let session = self.built.session.clone();
        let before = session.history();
        session.append_message(model)?;
        let saved = self.save_prompt_rows(display, origin, key, following);
        if saved.is_err() {
            session.replace_history(before)?;
        }
        saved
    }
}
