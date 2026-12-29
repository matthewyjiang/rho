//! Saved progress is per place. News across those places starts with the
//! first message that brought it, not the latest Discord message read.

use super::super::ids::{ChannelId, MessageId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(in crate::app::bot) fn advance(
    read: &mut BTreeMap<ChannelId, MessageId>,
    place: ChannelId,
    through: MessageId,
) {
    let last = read.entry(place).or_insert(through);
    *last = through.max(*last);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::bot) struct Unread {
    pub(in crate::app::bot) from: rho_protocol::MessageId,
    pub(in crate::app::bot) messages: usize,
}

impl Unread {
    pub(in crate::app::bot) fn add(
        unread: &mut Option<Self>,
        from: rho_protocol::MessageId,
        messages: usize,
    ) {
        unread.get_or_insert(Self { from, messages: 0 }).messages += messages;
    }
}
