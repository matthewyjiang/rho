//! Only a live, directly addressed human message can authorize a proposal.

use super::{
    addressed::by_person,
    approvals::shown,
    discord::wire::Message,
    ids::AccountId,
    record::{Discord, Level},
    Bots, ChannelId, Refused,
};
use rho_protocol::SessionId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LiveRequest {
    pub(super) revision: String,
    pub(super) author: String,
    pub(super) text: String,
}

fn direct(message: &Message, me: AccountId) -> bool {
    by_person(message)
        && message.kind == 0
        && message.author.id != me
        && message.mentions.iter().any(|account| account.id == me)
        && message.attachments.is_empty()
        && message.referenced_message.is_none()
        && super::addressed::addresses(message, me, /*role*/ None)
}

pub(super) fn quoted(text: &str) -> String {
    format!(
        "\"{}\"",
        text.chars()
            .flat_map(char::escape_default)
            .collect::<String>()
    )
}

impl Discord {
    pub(super) fn capture(&self, id: ChannelId, message: &Message) -> Option<LiveRequest> {
        let channel = self.channels.get(&id)?;
        (message.id > channel.noticed
            && self.level(id, message.author.id) == Level::Work
            && direct(message, self.account))
        .then(|| LiveRequest {
            revision: channel.work_approval.revision.clone(),
            author: shown(&message.author.username),
            text: message.content.clone(),
        })
    }
}

impl Bots {
    pub(crate) fn lead(&self, channel: ChannelId) -> Result<Option<SessionId>, Refused> {
        self.readable()?;
        let state = self.state();
        let added = state
            .record
            .discord()?
            .channels
            .get(&channel)
            .ok_or(Refused::NotAdded)?;
        Ok(added.lead.clone())
    }

    pub(crate) fn set_lead(
        &self,
        channel: ChannelId,
        lead: Option<SessionId>,
    ) -> Result<(), Refused> {
        self.change(|record, _| {
            let added = record
                .discord_mut()?
                .channels
                .get_mut(&channel)
                .ok_or(Refused::NotAdded)?;
            if added.lead != lead {
                added.invalidate_lead();
                added.lead = lead;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
