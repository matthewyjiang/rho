//! Bounded parent → child message queue, independent of the child's wire protocol.
//!
//! A message is a parent's course correction ([`ParentMessage::parent`]),
//! framed and shown as one, a message its host framed and renders
//! ([`ParentMessage::hosted`]), which tells the host once the run delivered
//! it, or a person's steer of a session's turn ([`ParentMessage::steer`]),
//! text and attachments, which they may withdraw until the run takes it.

use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, watch};

use rho_protocol::display::NotificationDelivery;

use super::PromptBlock;
use crate::{presentation::parent_message_card, run_artifacts::AttachmentEvent};

/// Existing Claude receipt: eight course-corrections provide a small backlog
/// without letting a stuck child grow an unbounded queue.
pub const PARENT_MESSAGE_QUEUE_CAPACITY: usize = 8;

/// One message for the child's running turn.
pub struct ParentMessage(MessageKind);

enum MessageKind {
    /// A parent's course correction, shown as the parent's card.
    Parent(String),
    /// A message its host framed and renders.
    Hosted {
        /// The message as the agent reads it.
        framed: String,
        /// What the run records as it delivers it.
        shown: Vec<AttachmentEvent>,
        /// What the run says if it never delivers it.
        undelivered: String,
        /// Told once the run delivered it; dropped unsent when it never
        /// did.
        delivered: oneshot::Sender<()>,
    },
    /// A person's steer of a session's turn, which they may withdraw until
    /// the run takes it.
    Steer {
        /// The steer as the agent reads it: text and images, in order.
        content: Vec<PromptBlock>,
        /// Where its person withdraws it, which says how far it got.
        ticket: SteerTicket,
        /// What the run records as it delivers it.
        shown: Vec<AttachmentEvent>,
        /// What the run says if it never delivers it.
        undelivered: String,
    },
}

/// How the run delivered a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivered {
    /// Injected into the turn in flight.
    Steered,
    /// Sent as the next turn's prompt, or with the run's first prompt.
    NextTurn,
}

/// The host learns here whether the run delivered a message it sent.
pub type DeliveryReceipt = oneshot::Receiver<()>;

impl ParentMessage {
    /// `text` from the parent.
    pub(crate) fn parent(text: String) -> Self {
        Self(MessageKind::Parent(text))
    }

    /// A message the agent reads as `framed`, which the run records as
    /// `shown` once it delivered it, or tells of with the notice
    /// `undelivered` if it never does; and the receipt that says it did.
    pub fn hosted(
        framed: String,
        shown: Vec<AttachmentEvent>,
        undelivered: String,
    ) -> (Self, DeliveryReceipt) {
        let (delivered, receipt) = oneshot::channel();
        (
            Self(MessageKind::Hosted {
                framed,
                shown,
                undelivered,
                delivered,
            }),
            receipt,
        )
    }

    /// A person's steer the agent reads as `content`, text and images in
    /// order, which the run records as `shown` once it delivered it, or
    /// tells of with the notice `undelivered` if it never does; and the
    /// ticket to withdraw it by, which also says how far it got.
    pub fn steer(
        content: Vec<PromptBlock>,
        shown: Vec<AttachmentEvent>,
        undelivered: String,
    ) -> (Self, SteerTicket) {
        let ticket = SteerTicket::default();
        let message = Self(MessageKind::Steer {
            content,
            ticket: ticket.clone(),
            shown,
            undelivered,
        });
        (message, ticket)
    }

    /// The message's text as the agent reads it. A steer's is its text
    /// blocks alone, which is all an ACP v1 steer carries: one with images
    /// ([`Self::has_images`]) goes as a prompt of its [`Self::content`].
    pub fn framed(&self) -> String {
        match &self.0 {
            MessageKind::Parent(text) => frame_parent_message(text),
            MessageKind::Hosted { framed, .. } => framed.clone(),
            MessageKind::Steer { content, .. } => super::prompt::text_of(content),
        }
    }

    pub(crate) fn has_images(&self) -> bool {
        let is_image = |block: &PromptBlock| matches!(block, PromptBlock::Image { .. });
        self.content().iter().any(is_image)
    }

    /// The message as the agent reads it, images included.
    pub(crate) fn content(&self) -> Vec<PromptBlock> {
        match &self.0 {
            MessageKind::Parent(_) | MessageKind::Hosted { .. } => {
                vec![PromptBlock::Text {
                    text: self.framed(),
                }]
            }
            MessageKind::Steer { content, .. } => content.clone(),
        }
    }

    /// The run takes the message to deliver: `false` for a steer its
    /// person withdrew, which the run then drops.
    fn take(&self) -> bool {
        match &self.0 {
            MessageKind::Parent(_) | MessageKind::Hosted { .. } => true,
            MessageKind::Steer { ticket, .. } => ticket.take(),
        }
    }

    /// The run delivered the message as `how` says: returns what it records
    /// of it, and tells a host that sent it.
    pub fn settle(self, how: Delivered) -> Vec<AttachmentEvent> {
        match self.0 {
            MessageKind::Parent(text) => {
                let (delivery, detail) = match how {
                    Delivered::Steered => (
                        NotificationDelivery::Received,
                        "steered into the running turn",
                    ),
                    Delivered::NextTurn => {
                        (NotificationDelivery::Queued, "sent as the next agent turn")
                    }
                };
                vec![AttachmentEvent::Message(Box::new(parent_message_card(
                    text,
                    delivery,
                    detail.into(),
                )))]
            }
            MessageKind::Hosted {
                shown, delivered, ..
            } => {
                // A host that stopped listening keeps nothing to put back.
                let _ = delivered.send(());
                shown
            }
            MessageKind::Steer { shown, ticket, .. } => {
                ticket.applied();
                shown
            }
        }
    }

    /// What the run says of a message it will never deliver.
    pub(crate) fn undelivered_notice(&self) -> &str {
        match &self.0 {
            MessageKind::Parent(_) => {
                "acp: a parent message was not delivered: the run ended before its next turn"
            }
            MessageKind::Hosted { undelivered, .. } | MessageKind::Steer { undelivered, .. } => {
                undelivered
            }
        }
    }
}

/// Cloneable port retained by the executor for a live delegated run.
#[derive(Clone, Debug)]
pub struct ParentMessageHandle {
    gate: Arc<Mutex<Option<mpsc::Sender<ParentMessage>>>>,
}

impl std::fmt::Debug for ParentMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParentMessage")
            .field("text", &self.framed())
            .finish_non_exhaustive()
    }
}

impl ParentMessageHandle {
    /// Accept a parent's body while the port is live (see
    /// [`Self::send_message`]).
    pub fn send(&self, text: String) -> Result<(), ParentMessageSendError> {
        self.send_message(ParentMessage::parent(text))
    }

    /// Accept `message` while the port is live. Enqueueing happens under the
    /// gate lock, so a successful return means the consumer will see it: no
    /// sender clone outlives the lock to race a seal or a final-empty close.
    pub fn send_message(&self, message: ParentMessage) -> Result<(), ParentMessageSendError> {
        let gate = self.gate.lock().expect("parent message gate");
        let sender = gate.as_ref().ok_or(ParentMessageSendError::Closed)?;
        sender.try_send(message).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => ParentMessageSendError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => ParentMessageSendError::Closed,
        })
    }
}

impl ParentMessageHandle {
    /// Waits until the queue takes another message, or the port closed.
    pub async fn room(&self) {
        let sender = self.gate.lock().expect("parent message gate").clone();
        if let Some(sender) = sender {
            let _ = sender.reserve().await;
        }
    }
}

/// Whether a run's host still owes it a message
/// ([`ParentMessageInbox::stay_while`]).
#[derive(Clone)]
pub struct Owed {
    /// Whether it does now, asked as a turn ends, so it must count work a
    /// call of that turn just started.
    pub now: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Changes whenever `now` may have.
    pub changed: watch::Receiver<()>,
}

/// Consumer paired with a parent-message port.
pub struct ParentMessageInbox {
    gate: Arc<Mutex<Option<mpsc::Sender<ParentMessage>>>>,
    receiver: mpsc::Receiver<ParentMessage>,
    /// The run's own message, which goes ahead of the queue and takes no
    /// place in it, so a full queue never keeps it out.
    first: Option<ParentMessage>,
    /// Whether the turn in flight takes no message now
    /// ([`Self::hold_while`]).
    holds: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    /// The message that arrived as the inbox began to hold, ahead of the
    /// queue.
    held: Option<ParentMessage>,
    /// What the host still owes the run ([`Self::stay_while`]).
    owed: Option<Owed>,
}

impl ParentMessageInbox {
    /// Keeps the run between turns while its host still owes it a message,
    /// such as the result of work the agent started with the host's tools:
    /// the run ends only once `owed` says none is.
    pub fn stay_while(&mut self, owed: Owed) {
        self.owed = Some(owed);
    }

    /// Whether the host still owes a message.
    pub(crate) fn is_owed(&self) -> bool {
        self.owed.as_ref().is_some_and(|owed| (owed.now)())
    }

    /// Resolves once the host owes no message, borrowing nothing.
    pub(crate) fn settled(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let owed = self.owed.clone();
        async move {
            let Some(Owed { now, mut changed }) = owed else {
                return;
            };
            // A host that went away owes nothing more.
            while now() && changed.changed().await.is_ok() {}
        }
    }

    /// Holds messages back from the turn in flight ([`Self::recv`]) while
    /// `holds` says so: they go as the next turn instead
    /// ([`Self::take_next_or_close`]).
    pub fn hold_while(&mut self, holds: impl Fn() -> bool + Send + Sync + 'static) {
        self.holds = Some(Box::new(holds));
    }

    fn holding(&self) -> bool {
        self.holds.as_ref().is_some_and(|holds| holds())
    }

    /// Reject later sends; bodies already queued remain drainable through recv.
    pub fn seal(&self) {
        *self.gate.lock().expect("parent message gate") = None;
    }

    /// Puts the run's own `message` ahead of the queued ones, in place of
    /// one still waiting there, for a turn in flight to take
    /// ([`Self::recv`]). One still waiting as the turn ends starts no turn
    /// ([`Self::take_next_or_close`]), whose reply would replace the run's
    /// answer; one the agent refused goes as the next turn, as any does.
    pub(crate) fn put_first(&mut self, message: ParentMessage) {
        self.first = Some(message);
    }

    /// The next queued message, or close the port when none is queued.
    /// Atomic with [`ParentMessageHandle::send_message`]: a racing send is
    /// either returned here (and the port stays open) or rejected as closed.
    /// A steer its person withdrew is skipped.
    pub fn take_next_or_close(&mut self) -> Option<ParentMessage> {
        let mut gate = self.gate.lock().expect("parent message gate");
        if let Some(held) = self.held.take().filter(ParentMessage::take) {
            return Some(held);
        }
        loop {
            match self.receiver.try_recv() {
                Ok(message) if message.take() => return Some(message),
                Ok(_) => {}
                Err(_) => {
                    *gate = None;
                    return None;
                }
            }
        }
    }

    /// The next message for the turn in flight, once one is queued; a steer
    /// its person withdrew is skipped. Never returns while the inbox holds
    /// ([`Self::hold_while`]), which it looks at as it is called and as a
    /// message arrives: call it again once the turn went on.
    pub async fn recv(&mut self) -> Option<ParentMessage> {
        if self.holding() {
            return std::future::pending().await;
        }
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        if let Some(held) = self.held.take().filter(ParentMessage::take) {
            return Some(held);
        }
        loop {
            let message = self.receiver.recv().await?;
            if self.holding() {
                self.held = Some(message);
                return std::future::pending().await;
            }
            if message.take() {
                return Some(message);
            }
        }
    }
}

impl Drop for ParentMessageInbox {
    fn drop(&mut self) {
        self.seal();
    }
}

/// How far a steer got, which its person withdraws it by
/// ([`ParentMessage::steer`]).
#[derive(Clone, Debug, Default)]
pub struct SteerTicket(Arc<Mutex<SteerProgress>>);

/// Where a steer stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SteerProgress {
    /// In the run's queue: withdrawing removes it.
    #[default]
    Queued,
    /// Withdrawn before the run took it: it never reaches the agent, and
    /// holds its place in the queue until the run skips it.
    Withdrawn,
    /// Withdrawn, and skipped by the run: out of the queue.
    Dropped,
    /// Sent to the agent, which has yet to take it.
    Sent,
    /// The agent took it.
    Applied,
}

impl SteerTicket {
    /// Withdraws the steer if the run has not taken it yet, and says where
    /// it stands now.
    pub fn withdraw(&self) -> SteerProgress {
        let mut progress = self.0.lock().expect("steer ticket");
        if *progress == SteerProgress::Queued {
            *progress = SteerProgress::Withdrawn;
        }
        *progress
    }

    /// Whether it still holds a place in the run's queue.
    pub fn queued(&self) -> bool {
        matches!(
            *self.0.lock().expect("steer ticket"),
            SteerProgress::Queued | SteerProgress::Withdrawn
        )
    }

    /// The run takes it out of the queue: to send it, unless it was
    /// withdrawn.
    fn take(&self) -> bool {
        let mut progress = self.0.lock().expect("steer ticket");
        let (next, sends) = match *progress {
            SteerProgress::Withdrawn | SteerProgress::Dropped => (SteerProgress::Dropped, false),
            SteerProgress::Queued | SteerProgress::Sent | SteerProgress::Applied => {
                (SteerProgress::Sent, true)
            }
        };
        *progress = next;
        sends
    }

    fn applied(&self) {
        *self.0.lock().expect("steer ticket") = SteerProgress::Applied;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ParentMessageSendError {
    #[error("delegated run is no longer accepting parent messages")]
    Closed,
    #[error("parent message queue is full: limit {PARENT_MESSAGE_QUEUE_CAPACITY} pending messages; wait for the child to take one")]
    QueueFull,
}

pub fn message_channel() -> (ParentMessageHandle, ParentMessageInbox) {
    let (sender, receiver) = mpsc::channel(PARENT_MESSAGE_QUEUE_CAPACITY);
    let gate = Arc::new(Mutex::new(Some(sender)));
    (
        ParentMessageHandle {
            gate: Arc::clone(&gate),
        },
        ParentMessageInbox {
            gate,
            receiver,
            first: None,
            holds: None,
            held: None,
            owed: None,
        },
    )
}

/// Same framing as Rho-runtime steering: a correction, not a new task.
pub(crate) fn frame_parent_message(text: &str) -> String {
    format!("Message from the parent session (not a new task - incorporate this into your current work):\n\n{text}")
}

#[cfg(test)]
#[path = "parent_messages_tests.rs"]
mod tests;
