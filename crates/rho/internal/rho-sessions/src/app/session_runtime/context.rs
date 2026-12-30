//! Context a host adds to a session between its turns: text the model
//! reads from its next turn on, saved with a row that shows what was added.
//! So is a prompt whose turn could not run it.

use rho_protocol::MessageOrigin;
use rho_sdk::{
    model::{Message, MessageTime},
    UserInput,
};

use super::{origin_stamp::stamp_origin, InsertedMessage, SessionRuntime};
use crate::session::{
    settled_turn::UserRow,
    tree::{DisplayMarks, DisplayRowOrigin, MessageKey},
    SnapshotReplay,
};

impl SessionRuntime {
    /// Adds `model` to the model's context and saves it as a user row that
    /// reads `display`, under `display_key` when given (see
    /// [`Self::save_user_rows`]), returning that row followed by
    /// `following` as saved. A failed save rolls the context back, so the
    /// live session never holds history its file lacks. No SDK run happens
    /// here, so no turn checkpoint is involved.
    pub fn append_context<const N: usize>(
        &mut self,
        model: String,
        display: Message,
        display_key: Option<MessageKey>,
        following: [Message; N],
    ) -> anyhow::Result<(InsertedMessage, [InsertedMessage; N])> {
        let model = Message::user_text(model);
        self.append_user(
            UserRow::Context,
            model,
            display,
            DisplayMarks::default(),
            display_key,
            following,
        )
    }

    /// Saves `prompt`, which `origin` wrote when the person did not, under
    /// `key`, for a turn that ends before it could run it. The next turn's
    /// model reads it as one sent before that turn's own, as it was typed: no
    /// command in it runs.
    pub fn keep_prompt(
        &mut self,
        prompt: &UserInput,
        origin: Option<MessageOrigin>,
        about: Option<Box<rho_protocol::PromptAbout>>,
        key: Option<MessageKey>,
    ) -> anyhow::Result<InsertedMessage> {
        let input = match about.as_deref() {
            Some(about) => crate::app::prompt_content::PromptContext::about(about, prompt)
                .map_err(anyhow::Error::msg)?,
            None => prompt.clone(),
        };
        let model = stamp_origin(input, origin.as_ref()).stamped(MessageTime::now());
        let [model, display] = [&model, prompt].map(|input| Message::User(input.blocks().into()));
        let (inserted, []) = self.append_user(
            UserRow::Prompt,
            model,
            display,
            DisplayMarks::prompt(origin, about),
            key,
            [],
        )?;
        Ok(inserted)
    }

    fn append_user<const N: usize>(
        &mut self,
        row: UserRow,
        model: Message,
        display: Message,
        marks: DisplayMarks,
        key: Option<MessageKey>,
        following: [Message; N],
    ) -> anyhow::Result<(InsertedMessage, [InsertedMessage; N])> {
        let session = self.built.session.clone();
        let before = session.history();
        session.append_message(model)?;
        let saved = self.save_user_rows(row, /*coming*/ None, display, marks, key, following);
        if saved.is_err() {
            session.replace_history(before)?;
        }
        saved
    }

    /// Saves `user`, its `marks` and kind `row`, under `user_key` if the host
    /// named one ([`PromptScope::key_user_message`]), with the rows `following`
    /// it as one node, and returns the rows a reload replays each message
    /// as, in order. `coming` is the model's copy, if the run has yet to add
    /// it to the live history: saved with the row, or a daemon killed before
    /// the run's first save shows a message that no model reads. An ephemeral
    /// runtime saves nothing, so its messages are unreplayed.
    ///
    /// [`PromptScope::key_user_message`]: super::PromptScope::key_user_message
    pub(super) fn save_user_rows<const N: usize>(
        &mut self,
        row: UserRow,
        coming: Option<Message>,
        user: Message,
        mut marks: DisplayMarks,
        user_key: Option<MessageKey>,
        following: [Message; N],
    ) -> anyhow::Result<(InsertedMessage, [InsertedMessage; N])> {
        let unreplayed = || {
            (
                InsertedMessage::Unreplayed,
                [(); N].map(|()| InsertedMessage::Unreplayed),
            )
        };
        let rows: Vec<Message> = std::iter::once(user).chain(following).collect();
        let Some(stored) = self.stored()?.cloned() else {
            return Ok(unreplayed());
        };
        // The display save precedes the SDK's next message. After a rewind
        // or rebind, its session-wide metadata can differ from the leaf's.
        self.built.session.advance_revision()?;
        let mut snapshot = self.durable_snapshot();
        if let Some(model) = coming {
            let history = snapshot.history().iter().cloned().chain([model]).collect();
            snapshot = SnapshotReplay::new(&snapshot, history).into_snapshot();
            // The live history lacks it still, which a save must not make of
            // the revision that has it.
            self.built.session.advance_revision()?;
        }
        if let Some(key) = &user_key {
            marks.keys.push((0, key.clone()));
        }
        let node = self.started_sessions.commit(snapshot, |snapshot| {
            stored.save_snapshot_node(snapshot, &rows, marks, row)
        })?;
        let saved_as = |row| {
            InsertedMessage::Saved(DisplayRowOrigin {
                node: node.clone(),
                row,
            })
        };
        let user = user_key.map_or_else(|| saved_as(0), InsertedMessage::Keyed);
        Ok((user, std::array::from_fn(|index| saved_as(index + 1))))
    }
}
