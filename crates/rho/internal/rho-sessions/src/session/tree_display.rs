//! A feed keeps row locations, not the model messages and tool output they name.
use super::{
    projection::groups::{links, Link},
    records::RecordReader,
    DisplayRowFormat, DisplayRowOrigin, MessageKey, NodeBody, NodeId, ProjectedMessage,
    RestoredNode, SessionTree, SettledTurn, Span, StoredDisplayMessage,
};
use super::{DisplayOutputs, SessionNode};
use crate::session::{display_rows::StoredDisplayRow, loaded_history::projected_row};
use anyhow::Context as _;
use rho_sdk::model::Message;
use serde::Deserialize;
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

impl<T> SessionNode<T> {
    pub(super) fn resolve_rows(
        &mut self,
        format: DisplayRowFormat,
        model: impl FnOnce(&T) -> &[Message],
    ) -> anyhow::Result<Vec<StoredDisplayMessage>> {
        let mut display_messages = StoredDisplayRow::resolve(
            std::mem::take(&mut self.display_messages),
            model(&self.transition),
            format,
            &self.timestamp,
            self.id.as_str(),
        )?;
        for (row, subagent) in std::mem::take(&mut self.display_subagents) {
            match display_messages.get_mut(row) {
                Some(message) => message.subagent = Some(subagent),
                None => {
                    tracing::warn!(target: "rho_coding_agent::session::tree", row, "display subagent names no saved row")
                }
            }
        }
        crate::session::display_marks::attach_user_marks(
            &mut display_messages,
            std::mem::take(&mut self.display_keys),
            std::mem::take(&mut self.display_origins).into_vec(),
            std::mem::take(&mut self.display_about).into_vec(),
        );
        Ok(display_messages)
    }
}

/// Display references only name inline history. Do not deserialize metadata,
/// reconstruct the checkpoint or follow the model's parent chain here.
#[derive(Deserialize)]
struct Inline {
    snapshot: Option<Messages>,
    delta: Option<Messages>,
}
#[derive(Deserialize)]
struct Messages {
    #[serde(alias = "appended_history")]
    history: Vec<Message>,
}
impl Inline {
    fn messages(&self) -> &[Message] {
        self.snapshot
            .as_ref()
            .or(self.delta.as_ref())
            .map_or(&[], |saved| saved.history.as_slice())
    }
}

pub(super) struct DisplayPayload {
    pub(super) id: NodeId,
    pub(super) display_messages: Vec<StoredDisplayMessage>,
    pub(super) display_outputs: DisplayOutputs,
}

#[derive(Clone, Debug)]
pub(super) struct DisplayIndex {
    pub(super) len: usize,
    pub(super) last: Option<usize>,
    pub(super) prompt: Option<(usize, StoredDisplayMessage)>,
    keys: Vec<MessageKey>,
    pub(super) links: Arc<[Link]>,
}

impl RestoredNode {
    pub(in crate::session) fn message_keys(&self) -> Vec<MessageKey> {
        match &self.indexed {
            Some(index) => index.keys.clone(),
            None => self
                .shown_rows()
                .filter_map(|(_, row)| row.key.clone())
                .collect(),
        }
    }
}

impl SessionTree {
    pub(crate) fn first_user_input(&self) -> anyhow::Result<Option<rho_sdk::UserInput>> {
        for node in self.active_path()? {
            if let Some((_, prompt)) = Self::first_prompt(node) {
                if let rho_sdk::model::Message::User(blocks) = &prompt.message {
                    return Ok(Some(crate::title::session_input(blocks)));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn display_record(
        &self,
        node: &RestoredNode,
        links: &Arc<[Link]>,
    ) -> Option<Arc<DisplayRecord>> {
        let NodeBody::Stored { span, .. } = node.record.transition else {
            return None;
        };
        let path = self.source.as_ref()?;
        Some(
            node.display_record
                .get_or_init(|| {
                    Arc::new(DisplayRecord {
                        links: Arc::clone(links),
                        path: Arc::clone(path),
                        id: node.id().clone(),
                        span: Mutex::new(span),
                        format: self.display_row_format(),
                    })
                })
                .clone(),
        )
    }

    /// Newly parsed rows can supply the first projection directly. Once it
    /// owns them, only picker data and keys have to stay in the tree.
    pub(in crate::session) fn release_display(&mut self) {
        for id in &self.order[self.released..] {
            let node = self.nodes.get_mut(id).expect("stored node");
            if !matches!(node.record.transition, NodeBody::Stored { .. }) {
                continue;
            }
            node.indexed = Some(Box::new(DisplayIndex {
                len: node.record.display_messages.len(),
                last: node.shown_rows().last().map(|(row, _)| row),
                prompt: Self::first_prompt(node).map(|(row, prompt)| (row, prompt.clone())),
                keys: node.message_keys(),
                links: links(&node.record.display_messages, &node.record.display_outputs).into(),
            }));
            node.record.display_messages = Vec::new();
            node.record.display_outputs = Vec::new();
        }
        self.released = self.order.len();
    }
}

#[derive(Debug)]
pub(super) struct DisplayRecord {
    links: Arc<[Link]>,
    path: Arc<Path>,
    id: NodeId,
    span: Mutex<Span>,
    format: DisplayRowFormat,
}

impl DisplayRecord {
    pub(super) fn location(&self) -> MutexGuard<'_, Span> {
        self.span
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn read(&self, reader: &mut RecordReader) -> anyhow::Result<DisplayPayload> {
        let span = *self.location();
        #[cfg(test)]
        AFTER_LOCATION.with(|hook| {
            if let Some(action) = hook.take() {
                action();
            }
        });
        // A metadata rewrite can fall between taking the range and opening
        // the file, or leave this reader holding the previous file.
        let mut record = reader
            .read_as::<Inline>(&self.path, span, &self.id)
            .or_else(|_| {
                *reader = RecordReader::default();
                let current = *self.location();
                reader.read_as(&self.path, current, &self.id)
            })?;
        let display_messages = record.resolve_rows(self.format, Inline::messages)?;
        // The replay numbers calls once at capture. A changed call or orphan
        // result must not consume the next saved call's id and metadata.
        anyhow::ensure!(
            links(&display_messages, &record.display_outputs).as_slice() == self.links.as_ref(),
            "saved calls changed"
        );
        Ok(DisplayPayload {
            id: record.id,
            display_messages,
            display_outputs: record.display_outputs,
        })
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_LOCATION: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Debug)]
pub(crate) struct RowSource {
    record: Arc<DisplayRecord>,
    row: usize,
    original_images: usize,
    pub(super) output: Option<(Arc<DisplayRecord>, usize)>,
}

impl RowSource {
    pub(super) fn new(record: Arc<DisplayRecord>, row: usize, message: &Message) -> Self {
        Self {
            record,
            row,
            original_images: match message {
                Message::ToolResult(result) => result.images.len(),
                _ => 0,
            },
            output: None,
        }
    }
    pub(super) fn save(&self, row: &ProjectedMessage) -> SavedRow {
        // The SDK migrates some legacy user blocks to model-only summaries
        // when decoding. Never count an event we cannot replay from disk.
        if matches!(&row.message, Message::User(_))
            && serde_json::to_vec(&row.message)
                .and_then(|bytes| serde_json::from_slice::<Message>(&bytes))
                .as_ref()
                .ok()
                != Some(&row.message)
        {
            return SavedRow::Inline(Box::new(row.clone()));
        }
        // A legacy image message was folded into this result on load. The
        // result's own record cannot reproduce the combined row.
        if matches!(&row.message, Message::ToolResult(result) if result.images.len() != self.original_images)
        {
            return SavedRow::Inline(Box::new(row.clone()));
        }
        SavedRow::Indexed {
            source: self.clone(),
            settled: row.settled.clone().map(Box::new),
            in_turn: row.in_turn,
            turn_end: row.turn_end,
        }
    }
}

#[derive(Debug)]
pub(crate) enum SavedRow {
    Inline(Box<ProjectedMessage>),
    Indexed {
        source: RowSource,
        settled: Option<Box<SettledTurn>>,
        in_turn: bool,
        turn_end: Option<super::TurnEnd>,
    },
}

/// One open file and the last decoded record per replay, including across
/// pulls for different events of the same row or record.
#[derive(Default)]
pub(crate) struct RowReader {
    reader: RecordReader,
    last: Option<(Arc<DisplayRecord>, DisplayPayload)>,
    outputs: Option<(Arc<DisplayRecord>, DisplayPayload)>,
}

impl RowReader {
    fn node<'a>(
        reader: &mut RecordReader,
        slot: &'a mut Option<(Arc<DisplayRecord>, DisplayPayload)>,
        record: &Arc<DisplayRecord>,
    ) -> anyhow::Result<&'a DisplayPayload> {
        if slot
            .as_ref()
            .is_none_or(|(old, _)| !Arc::ptr_eq(old, record))
        {
            let payload = record.read(reader);
            // A paused replay must not keep a Windows handle across a
            // settings rename. The decoded record still serves its other rows.
            #[cfg(windows)]
            {
                *reader = RecordReader::default();
            }
            *slot = Some((record.clone(), payload?));
        }
        Ok(&slot.as_ref().expect("record read").1)
    }

    pub(crate) fn read(&mut self, row: &SavedRow) -> anyhow::Result<ProjectedMessage> {
        let (source, settled, in_turn, turn_end) = match row {
            SavedRow::Inline(row) => return Ok((**row).clone()),
            SavedRow::Indexed {
                source,
                settled,
                in_turn,
                turn_end,
            } => (source, settled, *in_turn, *turn_end),
        };
        let node = Self::node(&mut self.reader, &mut self.last, &source.record)?;
        let mut message = node
            .display_messages
            .get(source.row)
            .context("session row is no longer available")?
            .clone();
        if let Some((output, index)) = &source.output {
            let batch = if Arc::ptr_eq(output, &source.record) {
                node
            } else {
                Self::node(&mut self.reader, &mut self.outputs, output)?
            };
            message.output = Some(
                batch
                    .display_outputs
                    .get(*index)
                    .context("session output is no longer available")?
                    .clone(),
            );
        }
        let origin = DisplayRowOrigin {
            node: source.record.id.clone(),
            row: source.row,
        };
        Ok(ProjectedMessage {
            settled: settled.as_deref().cloned(),
            in_turn,
            turn_end,
            ..projected_row(origin, message)
        })
    }
}

#[cfg(test)]
#[path = "tree_display_tests.rs"]
mod tests;
