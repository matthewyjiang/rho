//! The pull requests watched for people in a channel. The pull request
//! service watches each for the channel's session, as for any other; the
//! record says who asked, and what news a turn there has yet to tell of.

use rho_gateways::discord::ids::ChannelId;
use rho_protocol::{MessageOrigin, RhoNotice};
use serde::{Deserialize, Serialize};

use super::{
    answering::AskedTurn,
    owed::{Say, Sentence},
    record::{Ask, Channel},
    service::{Bots, Refused},
};
use crate::app::pull_requests::{News, NewsBatch, PrId};

/// A pull request that is watched, and for whom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Watch {
    pr: PrId,
    /// As [`super::work::Started::ask`].
    pub(crate) ask: Ask,
    /// What is still to be told.
    #[serde(default)]
    news: Vec<News>,
}

impl Watch {
    /// When its first news came, in unix milliseconds; `None` without any.
    pub(super) fn news_since(&self) -> Option<u64> {
        self.news.first().map(|news| news.at)
    }

    /// What the turn that tells of its news reads.
    pub(crate) fn turn(&self) -> AskedTurn {
        let news = crate::app::pull_request_news::updates(&self.news);
        AskedTurn {
            prompt: format!("[Rho] News of a pull request you watch for someone here. Post only if it is what they asked for: else end your turn without a post.\n\n{news}"),
            images: Vec::new(),
            origin: MessageOrigin::rho(RhoNotice::Notification),
            brings: None,
        }
    }
}

impl Bots {
    /// Whoever wrote `ask` is told of news of `pr`, whatever they may do by
    /// then: in each place the last who asked.
    pub(super) fn watch(&self, channel: ChannelId, ask: &Ask, pr: PrId) -> Result<(), Refused> {
        self.change(|record, _| {
            let added = record.discord_mut()?.channels.get_mut(&channel);
            let watches = &mut added.ok_or(Refused::NotAdded)?.watches;
            watches.retain(|watch| watch.pr != pr || watch.ask.thread != ask.thread);
            watches.push(Watch {
                pr,
                ask: ask.for_its_end(),
                news: Vec::new(),
            });
            Ok(())
        })
    }

    /// Nobody in `channel` is told of `pr` any more.
    pub(super) fn unwatch(&self, channel: ChannelId, pr: &PrId) {
        self.change_channel(channel, |channel| {
            channel.watches.retain(|watch| watch.pr != *pr);
        });
    }

    /// Has `news`, which came for `session`, told in its channel.
    pub(crate) fn tell_news(&self, session: &str, news: &NewsBatch) -> Result<(), Refused> {
        self.change(|record, _| {
            let channels = record.discord_mut()?.channels.values_mut();
            let of_session = |channel: &&mut Channel| {
                let talk = channel.talk.as_ref();
                talk.is_some_and(|talk| talk.session == session)
            };
            for watch in channels.filter(of_session).flat_map(|it| &mut it.watches) {
                let of = news.news.iter().filter(|news| news.pr == watch.pr);
                let shown = of.filter_map(|news| news.clone().for_others());
                watch.news.extend(shown);
            }
            Ok(())
        })
    }

    /// The watch in `channel` whose news a turn is to tell of first.
    pub(super) fn next_news(&self, channel: ChannelId) -> Option<Watch> {
        let state = self.state();
        let discord = state.record.discord().ok();
        let added = discord.filter(|_| state.live.can_read(channel))?;
        let watches = added.channels.get(&channel)?.watches.iter();
        let has_news = watches.filter(|watch| watch.news_since().is_some());
        has_news.min_by_key(|watch| watch.news_since()).cloned()
    }

    /// A turn read the news of `watch`, or none can, and is over. If it didn't
    /// get to its end, Rho says so.
    pub(crate) fn news_was_told(&self, channel: ChannelId, watch: &Watch, finished: bool) {
        self.change_channel(channel, |channel| {
            let read = &watch.news;
            channel.watches.retain_mut(|it| {
                if (&it.pr, &it.ask) != (&watch.pr, &watch.ask) {
                    return true;
                }
                // The turn may have begun another, which holds none of it.
                let mut news = it.news.iter();
                let over = news.any(|news| news.is_end() && read.contains(news));
                it.news.retain(|news| !read.contains(news));
                !over
            });
            if !finished {
                let (ask, what) = (watch.ask.clone(), Sentence::NotAnswered);
                let say = Say::instead_of_telling(ask, what, /*after*/ None);
                channel.to_say.push(say);
            }
        });
    }
}

#[cfg(test)]
#[path = "watching_tests.rs"]
mod tests;
