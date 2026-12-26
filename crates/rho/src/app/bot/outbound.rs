//! A linked message prepared for one private decision. Never a channel turn.

use std::{
    fmt::Write as _,
    sync::{Arc, Weak},
};

use super::{
    discord::api::{Api, Audience},
    ids::{AccountId, ChannelId, ServerId},
    post::{name, Place, Post, LONGEST},
    record::Approval,
    Bots,
};

pub(super) struct Outbound {
    bots: Bots,
    api: Arc<Api>,
    channel: ChannelId,
    link: Weak<()>,
    server: ServerId,
    bot: String,
    audience: Audience,
    post: Post,
    /// The owner's choice as this was prepared. Any later one ends the post.
    approval: Approval,
}

const CHANGED: &str =
    "Check the linked channel, server, bot and member IDs. The route is unavailable or changed.";
const APPROVAL_CHANGED: &str =
    "The approval setting for posts to this channel changed, so nothing was sent. Tell your owner to ask again.";

fn id(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id != 0 && id.to_string() == value)
        .ok_or_else(|| {
            "Ask for the exact numeric channel and member IDs, not names or links.".to_owned()
        })
}

impl Bots {
    pub(super) async fn outbound(
        &self,
        destination: &str,
        mentions: &[String],
        text: &str,
        current: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Outbound, String> {
        let channel = ChannelId(id(destination)?);
        if text.trim().is_empty() || text.contains("<@") {
            return Err(
                "Supply message text and put Discord mentions only in the separate member list."
                    .to_owned(),
            );
        }
        // Discord accepts up to 100 users in allowed_mentions.
        if mentions.len() > 100 {
            return Err(format!(
                "Discord allows 100 mentions; got {}.",
                mentions.len()
            ));
        }
        let mut accounts = Vec::new();
        let mut units = text.encode_utf16().count();
        for member in mentions {
            let account = AccountId(id(member)?);
            if accounts.contains(&account) {
                return Err("Name each member ID just once.".to_owned());
            }
            units += name(account).len();
            accounts.push(account);
        }
        if units > LONGEST {
            return Err(format!(
                "Discord allows {LONGEST} UTF-16 units including mentions; got {units}."
            ));
        }
        let (api, link, server, bot, approval) = {
            let state = self.state();
            let discord = state.record.discord().map_err(|_| CHANGED)?;
            let room = discord.channels.get(&channel).ok_or(CHANGED)?;
            (
                state.live.api.clone().ok_or(CHANGED)?,
                Arc::downgrade(&room.link),
                room.server.id,
                state.record.name().map_err(|_| CHANGED)?.to_owned(),
                room.post_approval.clone(),
            )
        };
        let audience = api
            .audience(server, channel, &accounts, current)
            .await
            .map_err(|why| format!("{CHANGED} {why}"))?;
        let outbound = Outbound {
            bots: self.clone(),
            api,
            link,
            server,
            channel,
            bot,
            audience,
            approval,
            post: Post::new(
                text,
                accounts,
                format!("{:024x}", rand::random::<u128>() >> 32),
            ),
        };
        if !current() || !outbound.linked() {
            return Err(outbound.changed().to_owned());
        }
        Ok(outbound)
    }
}

impl Outbound {
    fn linked(&self) -> bool {
        let state = self.bots.state();
        let live = &state.live;
        let Ok(discord) = state.record.discord() else {
            return false;
        };
        let Some(room) = discord.channels.get(&self.channel) else {
            return false;
        };
        let verified = &self.audience;
        live.api
            .as_ref()
            .is_some_and(|api| Arc::ptr_eq(api, &self.api))
            && self.link.ptr_eq(&Arc::downgrade(&room.link))
            && live.can_read(self.channel)
            && live.servers.contains_key(&self.server)
            && state.record.name() == Ok(self.bot.as_str())
            && discord.application == verified.application
            && discord.owner.id == verified.owner
            && discord.account == verified.bot
            && !verified.username.trim().is_empty()
            && room.server.id == self.server
            && room.server.name == verified.server
            && room.name == verified.channel
            && room.post_approval == self.approval
    }

    /// Whether the owner must confirm it before [`Self::send`].
    pub(super) fn needs_approval(&self) -> bool {
        self.approval.required
    }

    /// What says why it is not [`Self::linked`] any more.
    fn changed(&self) -> &'static str {
        let state = self.bots.state();
        let discord = state.record.discord().ok();
        match discord.and_then(|discord| discord.channels.get(&self.channel)) {
            Some(room)
                if self.link.ptr_eq(&Arc::downgrade(&room.link))
                    && room.post_approval != self.approval =>
            {
                APPROVAL_CHANGED
            }
            _ => CHANGED,
        }
    }

    pub(super) fn preview(&self) -> String {
        let audience = &self.audience;
        let mut preview = format!(
            "Post one message on Discord, visible to the channel. In quotes, ␠ is a space.\nBot {} as {} ({})\nServer {} ({})\nChannel {} ({})\n",
            quote(&self.bot), quote(&audience.username), audience.bot, quote(&audience.server), self.server, quote(&audience.channel), self.channel,
        );
        if audience.members.is_empty() {
            preview.push_str("No mentions.\n");
        }
        for (id, name) in &audience.members {
            writeln!(
                preview,
                "Mention and possibly notify {} ({id})",
                quote(name)
            )
            .unwrap();
        }
        write!(
            preview,
            "Exact message including mentions: {}",
            quote(&self.post.text)
        )
        .unwrap();
        preview
    }

    pub(super) async fn send(
        self,
        current: impl Fn() -> bool + Send + Sync,
    ) -> Result<String, String> {
        let authorized = || current() && self.linked();
        let verified = self
            .api
            .audience(self.server, self.channel, &self.post.mention, &authorized)
            .await
            .map_err(|why| format!("{} {why}", self.changed()))?;
        if verified != self.audience {
            return Err(CHANGED.to_owned());
        }
        let place = Place {
            channel: self.channel,
            reply_to: None,
        };
        let sent = self
            .api
            .post_once(place, &self.post, verified.bot, &authorized)
            .await;
        let message = self
            .bots
            .post_result(self.channel, place, &self.post, sent)
            .map_err(|why| {
                format!("Delivery not confirmed: {why}. Check Discord before sending again.")
            })?;
        Ok(format!(
            "https://discord.com/channels/{}/{}/{message}",
            self.server, self.channel
        ))
    }
}

// One quoted field per line, including for controls, bidi overrides and lookalikes.
fn quote(text: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in text.chars() {
        match ch {
            ' ' => quoted.push('␠'),
            '!'..='~' if !matches!(ch, '"' | '\\' | '`' | '*' | '[' | ']' | '~' | '|') => {
                quoted.push(ch)
            }
            '"' | '\\' | '\n' | '\r' | '\t' => quoted.extend(ch.escape_default()),
            _ => quoted.extend(ch.escape_unicode()),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
#[path = "outbound_tests.rs"]
mod tests;
