//! Context a host adds to a session between its turns: text the model
//! reads from its next turn on, saved with a row that shows what was added.
//! So is a prompt whose turn could not run it.

use rho_protocol::MessageOrigin;
use rho_sdk::{
    model::{Message, MessageTime},
    SessionSnapshot, UserInput,
};

use super::{origin_stamp::stamp_origin, InsertedMessage, SessionRuntime};
use crate::session::{
    settled_turn::UserRow,
    tree::{DisplayMarks, DisplayRowOrigin, MessageKey},
};

impl SessionRuntime {
    /// Adds `model` to the model's context and saves it as a user row that
    /// reads `display`, under `display_key` when given (see
    /// [`Self::save_user_rows`]), returning that row followed by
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
        self.append_user(
            UserRow::Context,
            model,
            display,
            /*origin*/ None,
            display_key,
            following,
        )
    }

    /// Saves `prompt`, which `origin` wrote when the person did not, under
    /// `key`, for a turn that ends before it could run it. The next turn's
    /// model reads it as one sent before that turn's own, as it was typed: no
    /// command in it runs.
    pub(crate) fn keep_prompt(
        &mut self,
        prompt: &UserInput,
        origin: Option<MessageOrigin>,
        key: Option<MessageKey>,
    ) -> anyhow::Result<InsertedMessage> {
        let model = stamp_origin(prompt.clone(), origin.as_ref()).stamped(MessageTime::now());
        let [model, display] = [&model, prompt].map(|input| Message::User(input.blocks().into()));
        let (inserted, []) = self.append_user(UserRow::Prompt, model, display, origin, key, [])?;
        Ok(inserted)
    }

    fn append_user<const N: usize>(
        &mut self,
        row: UserRow,
        model: Message,
        display: Message,
        origin: Option<MessageOrigin>,
        key: Option<MessageKey>,
        following: [Message; N],
    ) -> anyhow::Result<(InsertedMessage, [InsertedMessage; N])> {
        let session = self.built.session.clone();
        let before = session.history();
        session.append_message(model)?;
        let saved = self.save_user_rows(row, /*coming*/ None, display, origin, key, following);
        if saved.is_err() {
            session.replace_history(before)?;
        }
        saved
    }

    /// Saves `user`, which `row` says what it is and `origin` wrote when the
    /// person did not, under `user_key` when the host named one (see
    /// [`PromptScope::key_user_message`]), with the display rows `following`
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
        origin: Option<MessageOrigin>,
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
            snapshot = followed_by(&snapshot, model);
            // The live history lacks it still, which a save must not make of
            // the revision that has it.
            self.built.session.advance_revision()?;
        }
        let marks = DisplayMarks {
            keys: user_key.iter().map(|key| (0, key.clone())).collect(),
            origins: origin.into_iter().map(|origin| (0, origin)).collect(),
            ..DisplayMarks::default()
        };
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

/// `snapshot` with `message` at the end of its history.
fn followed_by(snapshot: &SessionSnapshot, message: Message) -> SessionSnapshot {
    let history = snapshot.history().iter().cloned().chain([message]);
    let followed = SessionSnapshot::new(
        snapshot.session_id().clone(),
        snapshot.revision(),
        history.collect(),
        snapshot.provider().clone(),
        snapshot.compaction().clone(),
    );
    let followed = match snapshot.prompt_cache_key() {
        Some(key) => followed.with_prompt_cache_key(key),
        None => followed,
    };
    let metadata = snapshot.metadata().iter();
    metadata.fold(followed, |followed, (key, value)| {
        followed.with_metadata(key, value)
    })
}
