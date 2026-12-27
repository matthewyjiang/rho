//! Only a live, directly addressed human message can authorize a proposal.
//! What comes back of one is only what the lead sends as its reply to it.

use super::{
    addressed::by_person,
    discord::wire::Message,
    ids::AccountId,
    record::{Ask, Channel, Discord, Level},
    work::shortened,
    Bots, ChannelId, Refused,
};
use crate::app::{pull_requests::unix_ms, self_questions::QuestionId};
use rho_protocol::SessionId;
use serde::{Deserialize, Serialize};

/// How many messages without a reply a channel keeps, so that ones the lead
/// never replies to don't pile up.
pub(super) const MOST_HANDED: usize = 20;

/// A message the channel's lead has, until whoever asked for it heard the
/// reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Handed {
    pub(super) id: QuestionId,
    /// As [`super::work::Started::ask`].
    pub(super) ask: Ask,
    pub(super) task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reply: Option<String>,
    /// When the reply came, in unix milliseconds. An older Rho saved none, so
    /// its replies are told first.
    #[serde(default)]
    pub(super) replied_ms: u64,
}

impl Channel {
    /// The lead got one more message, so the oldest without a reply may go.
    pub(super) fn keep_newest_handed(&mut self) {
        let open = |handed: &Handed| handed.reply.is_none();
        if self.handed.iter().filter(|it| open(it)).count() > MOST_HANDED {
            if let Some(oldest) = self.handed.iter().position(open) {
                self.handed.remove(oldest);
            }
        }
    }

    /// Takes message `id` to the lead off. `false` if it is gone.
    pub(super) fn take_handed(&mut self, id: &QuestionId) -> bool {
        let found = self.handed.iter().position(|handed| handed.id == *id);
        found.map(|at| self.handed.remove(at)).is_some()
    }
}

#[derive(Clone, Debug)]
pub(super) struct LiveRequest {
    pub(super) revision: String,
    pub(super) message: std::sync::Arc<Message>,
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
            message: std::sync::Arc::new(message.clone()),
        })
    }
}

impl Bots {
    /// `lead` replies to message `id`. `false` if it is not open to it: a
    /// channel forgets its messages once another lead is designated.
    pub(super) fn lead_replied(
        &self,
        lead: &SessionId,
        id: &str,
        reply: &str,
    ) -> Result<bool, Refused> {
        self.change(|record, _| {
            let channels = record.discord_mut()?.channels.values_mut();
            let handed = channels
                .filter(|channel| channel.lead.as_ref() == Some(lead))
                .flat_map(|channel| &mut channel.handed)
                .find(|handed| handed.id.as_str() == id && handed.reply.is_none());
            Ok(handed
                .map(|handed| {
                    handed.reply = Some(shortened(reply.to_owned()));
                    handed.replied_ms = unix_ms();
                })
                .is_some())
        })
    }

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
