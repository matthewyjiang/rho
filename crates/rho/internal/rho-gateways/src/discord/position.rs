//! Saved progress is per place. News across those places starts with the
//! first message that brought it, not the latest Discord message read.

use super::ids::{ChannelId, MessageId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub fn advance(read: &mut BTreeMap<ChannelId, MessageId>, place: ChannelId, through: MessageId) {
    let last = read.entry(place).or_insert(through);
    *last = through.max(*last);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    pub from: rho_protocol::MessageId,
    pub messages: usize,
}

impl Unread {
    pub fn add(unread: &mut Option<Self>, from: rho_protocol::MessageId, messages: usize) {
        unread.get_or_insert(Self { from, messages: 0 }).messages += messages;
    }
}
