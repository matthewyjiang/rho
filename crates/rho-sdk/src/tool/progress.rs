use std::num::NonZeroUsize;

use tokio::sync::mpsc;

use super::{text_filter::TextFilter, ToolMetadata};

/// Progress emitted during one tool invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolProgress {
    message: String,
    completed_units: Option<u64>,
    total_units: Option<u64>,
    metadata: ToolMetadata,
}

impl ToolProgress {
    /// Its message and metadata, filtered.
    pub(crate) fn filter_text(self, filter: &TextFilter) -> Self {
        let Self {
            message,
            completed_units,
            total_units,
            metadata,
        } = self;
        Self {
            message: filter.string(message),
            completed_units,
            total_units,
            metadata: metadata.filter_text(filter),
        }
    }

    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            completed_units: None,
            total_units: None,
            metadata: ToolMetadata::default(),
        }
    }

    pub fn units(mut self, completed: u64, total: u64) -> Self {
        self.completed_units = Some(completed);
        self.total_units = Some(total);
        self
    }

    pub fn with_metadata(mut self, metadata: ToolMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn completed_units(&self) -> Option<u64> {
        self.completed_units
    }

    pub fn total_units(&self) -> Option<u64> {
        self.total_units
    }

    pub fn metadata(&self) -> &ToolMetadata {
        &self.metadata
    }
}

/// Sending side of a bounded tool-progress channel.
#[derive(Clone, Debug)]
pub struct ToolProgressSender {
    sender: mpsc::Sender<ToolProgress>,
    /// The runtime's text filter, which each update passes as it is sent.
    filter: Option<TextFilter>,
}

impl ToolProgressSender {
    /// Sends progress with backpressure. Returns `false` if the host dropped it.
    pub async fn send(&self, progress: ToolProgress) -> bool {
        let progress = match &self.filter {
            Some(filter) => progress.filter_text(filter),
            None => progress,
        };
        self.sender.send(progress).await.is_ok()
    }

    /// Filters every update sent from here on with `filter`, if any.
    pub(crate) fn with_text_filter(mut self, filter: Option<TextFilter>) -> Self {
        self.filter = filter;
        self
    }
}

/// Receiving side of a bounded tool-progress channel.
#[derive(Debug)]
pub struct ToolProgressReceiver {
    receiver: mpsc::Receiver<ToolProgress>,
}

impl ToolProgressReceiver {
    pub async fn recv(&mut self) -> Option<ToolProgress> {
        self.receiver.recv().await
    }

    pub(crate) fn try_recv(&mut self) -> Option<ToolProgress> {
        self.receiver.try_recv().ok()
    }

    pub(crate) fn poll_recv(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<ToolProgress>> {
        self.receiver.poll_recv(cx)
    }
}

/// Creates a bounded progress channel. Capacity is explicit and never zero.
pub fn tool_progress_channel(capacity: NonZeroUsize) -> (ToolProgressSender, ToolProgressReceiver) {
    let (sender, receiver) = mpsc::channel(capacity.get());
    (
        ToolProgressSender {
            sender,
            filter: None,
        },
        ToolProgressReceiver { receiver },
    )
}
