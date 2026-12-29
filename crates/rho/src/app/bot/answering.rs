//! The record and Discord as the daemon's turns use them: which @ is next,
//! what its turn reads, and what Rho itself says.

use rho_protocol::{ContentBlock, MessageOrigin};
use tokio::sync::MutexGuard;

use super::{
    backlog::{Asked, Backlog, MemberAvatars, Span},
    discord::post::{Place, Post},
    discord::{
        api::{Api, ApiError},
        wire::Message,
    },
    files::Files,
    ids::{AccountId, ChannelId, MessageId},
    modes::Modes,
    news::{Brings, CHAT_MOVED},
    owed::{Say, Sentence, Talk, TurnWas},
    record::{Ask, Channel, Discord, Level},
    service::{Bots, Refused, State},
    watching::Watch,
    work::OverWork,
};

/// A turn to start: what its model is sent, and who asked.
pub(crate) struct AskedTurn {
    pub(crate) prompt: String,
    /// What follows the prompt, which numbers them.
    pub(crate) images: Vec<ContentBlock>,
    pub(crate) origin: MessageOrigin,
    /// What of the channel it brings, if it answers an @.
    pub(crate) brings: Option<Brings>,
}

/// What the next turn in a channel is for.
pub(crate) enum NextTurn {
    Ask(Ask),
    Over(OverWork),
    News(Watch),
}

/// Held while a task answers in a channel, so what waits there has its place
/// before the messages sent to its session later ([`Bots::waits_since`]).
/// Without one, as while Discord can't be reached, it holds up none.
pub(crate) struct Attending {
    bots: Bots,
    channel: ChannelId,
}

impl Drop for Attending {
    fn drop(&mut self) {
        self.bots.state().live.attended.remove(&self.channel);
    }
}

impl Bots {
    /// The caller answers in `channel` until it drops the result.
    pub(crate) fn attend(&self, channel: ChannelId) -> Attending {
        self.state().live.attended.insert(channel);
        Attending {
            bots: self.clone(),
            channel,
        }
    }

    /// Since when the first of what a turn in `channel` is to answer or tell
    /// waits, in unix milliseconds, if someone sees to it.
    pub(super) fn waits_since(&self, channel: ChannelId) -> Option<u64> {
        let state = self.state();
        let live = &state.live;
        if !live.attended.contains(&channel) || !live.can_read(channel) {
            return None;
        }
        let added = state.record.discord().ok()?.channels.get(&channel)?;
        let asks = added
            .waiting
            .iter()
            .map(|ask| ask.message.at_ms().unsigned_abs());
        let news = added.watches.iter().filter_map(Watch::news_since);
        asks.chain(added.work_over_since()).chain(news).min()
    }

    /// The channels where an @ waits or Rho has something to say, but those
    /// the bot can't read; none while it isn't connected, as its app may have
    /// another owner by then.
    pub(crate) fn channels_to_answer(&self) -> Vec<ChannelId> {
        let state = self.state();
        let discord = state.record.discord().ok();
        let waits = |channel: &Channel| {
            !channel.waiting.is_empty()
                || !channel.to_say.is_empty()
                || channel.has_work_to_tell()
                || channel
                    .watches
                    .iter()
                    .any(|watch| watch.news_since().is_some())
        };
        discord
            .into_iter()
            .flat_map(|discord| &discord.channels)
            .filter(|(id, channel)| waits(channel) && state.live.can_read(**id))
            .map(|(id, _)| *id)
            .collect()
    }

    /// As the daemon starts: the turns an earlier one left are over.
    pub(crate) fn no_turn_runs(&self) {
        let ended = self.change(|record, _| {
            let discord = record.discord_mut().ok();
            let channels = discord
                .into_iter()
                .flat_map(|discord| discord.channels.iter_mut());
            channels.for_each(|(id, channel)| {
                channel.recover_sending();
                channel.turn_was(*id, TurnWas::Unread, /*modes*/ None)
            });
            Ok(())
        });
        if let Err(error) = ended {
            tracing::warn!(%error, "could not tell whom the bot left without an answer");
        }
    }

    /// Changes `channel`'s part of the record, if it is still there.
    pub(super) fn change_channel(&self, channel: ChannelId, change: impl FnOnce(&mut Channel)) {
        let changed = self.change(|record, _| {
            let discord = record.discord_mut().ok();
            if let Some(added) = discord.and_then(|discord| discord.channels.get_mut(&channel)) {
                change(added);
            }
            Ok(())
        });
        if let Err(error) = changed {
            tracing::warn!(%channel, %error, "could not save the bot");
        }
    }

    /// What a turn in `channel` is for next: the first that came of the work
    /// and news to tell of and the @s, as [`Self::waits_since`] counts them.
    pub(crate) fn next_turn(&self, channel: ChannelId) -> Result<Option<NextTurn>, Refused> {
        let over = self.next_over(channel)?;
        let over = over.map(|over| (Some(over.at_ms), NextTurn::Over(over)));
        let news = self.next_news(channel);
        let news = news.map(|watch| (watch.news_since(), NextTurn::News(watch)));
        let ask = self.next_ask(channel)?;
        let ask = ask.map(|ask| (Some(ask.message.at_ms().unsigned_abs()), NextTurn::Ask(ask)));
        let first = [over, news, ask].into_iter().flatten();
        Ok(first.min_by_key(|(at, _)| *at).map(|(_, next)| next))
    }

    /// The @ whose turn is next in `channel`, by what its asker may do now
    /// and the limit for bots. It waits on until [`Self::take_ask`].
    pub(crate) fn next_ask(&self, channel: ChannelId) -> Result<Option<Ask>, Refused> {
        self.change(|record, live| {
            let discord = record.discord_mut().ok().filter(|_| live.can_read(channel));
            Ok(discord.and_then(|discord| discord.next_ask(channel)))
        })
    }

    /// Has the turn that starts in `session` answer `ask`, in one save: the
    /// @ waits no more, and its asker is owed an answer. `false` if the @
    /// can't be answered so any more.
    pub(crate) fn take_ask(
        &self,
        channel: ChannelId,
        ask: &Ask,
        session: &str,
    ) -> Result<bool, Refused> {
        self.change(|record, live| {
            let discord = record.discord_mut().ok().filter(|_| live.is_connected());
            Ok(discord.is_some_and(|discord| discord.take_ask(channel, ask, session)))
        })
    }

    /// No session can answer `ask`.
    pub(crate) fn cannot_answer(&self, channel: ChannelId, ask: &Ask) {
        self.change_channel(channel, |channel| {
            channel
                .waiting
                .retain(|waiting| waiting.message != ask.message);
            let by_bot = channel.accounts.get(&ask.asker);
            if !by_bot.is_some_and(|account| account.bot) {
                let (ask, what) = (ask.clone(), Sentence::NotAnswered);
                channel.to_say.push(Say::new(ask, what));
            }
        });
    }

    /// The turn that answered in `channel` ended, and wants no work.
    pub(crate) fn turn_was(&self, channel: ChannelId, was: TurnWas) {
        self.turn_with_work_was(channel, was, /*modes*/ None);
    }

    /// As [`Self::turn_was`]; `modes` decide what the work it wants runs in, if
    /// they could be told.
    pub(crate) fn turn_with_work_was(
        &self,
        channel: ChannelId,
        was: TurnWas,
        modes: Option<Modes>,
    ) {
        let changed = self.change(|record, _| {
            if let Ok(discord) = record.discord_mut() {
                discord.turn_was(channel, was, modes);
            }
            Ok(())
        });
        if let Err(error) = changed {
            tracing::warn!(%channel, %error, "could not save how a turn of the bot ended");
        }
    }

    /// A message was posted that answers `ask`.
    pub(super) fn answered(&self, channel: ChannelId, answered: &Ask) {
        self.change_channel(channel, |channel| {
            channel.answered(|ask| ask == answered);
        });
    }

    /// Whether the account that wrote `ask` may still have an answer.
    pub(crate) fn may_still_ask(&self, channel: ChannelId, ask: &Ask) -> bool {
        let state = self.state();
        // Never more than when he wrote it.
        let may = |discord: &Discord| ask.level.min(discord.level(channel, ask.asker));
        state
            .record
            .discord()
            .is_ok_and(|discord| may(discord) > Level::None)
    }

    /// Held while a channel's session is found or started, so that there is
    /// one.
    pub(crate) async fn opening(&self) -> MutexGuard<'_, ()> {
        self.0.opening.lock().await
    }

    /// The session that answers in `channel`; `None` where a new one is to.
    pub(crate) fn session_of(&self, channel: ChannelId) -> Result<Option<String>, Refused> {
        let state = self.state();
        let discord = state.record.discord()?;
        let added = discord.channels.get(&channel).ok_or(Refused::NotAdded)?;
        Ok(added.talk.as_ref().map(|talk| talk.session.clone()))
    }

    /// `session` answers in `channel` from now on, and has read nothing.
    pub(crate) fn set_session(&self, channel: ChannelId, session: &str) -> Result<(), Refused> {
        self.change(|record, _| {
            let discord = record.discord_mut()?;
            let added = discord
                .channels
                .get_mut(&channel)
                .ok_or(Refused::NotAdded)?;
            added.end_talk();
            added.talk = Some(Talk {
                session: session.to_owned(),
                ..Default::default()
            });
            Ok(())
        })
    }

    /// Whether `session` answers in a channel, or did.
    pub(crate) fn has_session(&self, session: &str) -> bool {
        let state = self.state();
        let mut channels = state.record.discord().into_iter();
        channels.any(|discord| {
            discord.channels.values().any(|channel| {
                let talk = channel.talk.iter().map(|talk| &talk.session);
                talk.chain(&channel.earlier).any(|id| id == session)
            })
        })
    }

    /// The name of `channel`.
    pub(crate) fn name_of(&self, channel: ChannelId) -> Result<String, Refused> {
        let state = self.state();
        let discord = state.record.discord()?;
        let added = discord.channels.get(&channel).ok_or(Refused::NotAdded)?;
        Ok(added.name.clone())
    }

    /// What the turn that answers `ask` reads: the @ as it stands now, after
    /// what was written there since the session last read. `None` for one
    /// that was deleted, which waits no more, and where the bot can't read,
    /// where it does.
    pub(crate) async fn read_ask(
        &self,
        channel: ChannelId,
        ask: &Ask,
    ) -> Result<Option<AskedTurn>, Refused> {
        let api = self.api().await?;
        let place = ask.thread.unwrap_or(channel);
        let (me, owner, avatars, read, chat_moved, channel_name, role, my_name) = {
            let state = self.state();
            let discord = state.record.discord()?;
            let added = discord.channels.get(&channel).ok_or(Refused::NotAdded)?;
            let talk = added.talk.as_ref();
            let read = talk.and_then(|talk| talk.read.get(&place).copied());
            let by_owner = ask.asker == discord.owner.id;
            let chat_moved = by_owner && talk.is_some_and(|talk| talk.chat_moved);
            let server = state.live.servers.get(&added.server.id);
            let role = server.and_then(|server| server.role);
            let avatars = server.map_or_else(
                || MemberAvatars::new(added.server.id),
                |s| s.avatars.clone(),
            );
            let my_name = state.record.name()?.to_owned();
            (
                discord.account,
                discord.owner.id,
                avatars,
                read,
                chat_moved,
                added.name.clone(),
                role,
                my_name,
            )
        };
        let message = if let Some(live) = &ask.live {
            (*live.message).clone()
        } else {
            match api.message(place, ask.message).await {
                // It waits on, if no message here can be read.
                Err(ApiError::NotShown) if !self.still_reads(&api, channel).await? => {
                    return Ok(None)
                }
                Err(ApiError::NotShown) => {
                    self.change_channel(channel, |channel| {
                        channel
                            .waiting
                            .retain(|waiting| waiting.message != ask.message);
                    });
                    return Ok(None);
                }
                message => message?,
            }
        };
        let mut files = Files::new(&api);
        let asked = Asked::read(
            &mut files,
            &message,
            me,
            owner,
            &avatars,
            ask.thread.is_some(),
        )
        .await;
        if let Some(to) = &message.referenced_message {
            // Before those of the backlog, which can use up the limit.
            for image in to.attachments.iter().filter(|file| file.is_image()) {
                files.show(image).await;
            }
        }
        let span = Span {
            place,
            after: read.unwrap_or(MessageId(0)),
            ask: ask.message,
        };
        let mut backlog =
            Backlog::read(&mut files, &span, me, owner, avatars, asked.bytes()).await?;
        if let Some(to) = &message.referenced_message {
            backlog.add_unless_there(&mut files, to, me).await;
        }
        if let (Some(thread), None) = (ask.thread, read) {
            // A thread started from a message has its id, and doesn't hold
            // it; one started from none has nothing there.
            match api.message(channel, MessageId(thread.0)).await {
                Err(ApiError::NotShown) => {}
                started_from => {
                    let started_from = started_from?;
                    backlog
                        .add_unless_there(&mut files, &started_from, me)
                        .await;
                }
            }
        }
        let images = files.into_shown();
        let prompt = backlog.prompt(&asked, !images.is_empty());
        Ok(Some(AskedTurn {
            prompt: match chat_moved {
                true => format!("{CHAT_MOVED}\n\n{prompt}"),
                false => prompt,
            },
            images,
            brings: Some(Brings {
                place,
                read: ask.message,
                messages: backlog.others + 1,
                chat_moved,
            }),
            origin: backlog.origin(asked, channel_name, role, &my_name),
        }))
    }

    /// Shows for about ten seconds that the bot is writing. Best effort.
    pub(crate) async fn show_typing(&self, channel: ChannelId, ask: &Ask) {
        let typing = async {
            let api = self.api().await?;
            api.typing(ask.thread.unwrap_or(channel)).await?;
            Ok::<_, Refused>(())
        };
        if let Err(error) = typing.await {
            tracing::debug!(%channel, %error, "could not show that the bot is typing");
        }
    }

    /// Says what Rho itself has yet to say in `channel`, each once: one that
    /// was posted, or whose @ was answered, before Rho could save that, is
    /// found below its @. Where the bot can't read, that waits too.
    pub(crate) async fn say_owed(&self, channel: ChannelId) -> Result<(), Refused> {
        loop {
            let (me, say) = {
                let state = self.state();
                let discord = state.record.discord().ok();
                let Some(discord) = discord.filter(|_| state.live.can_read(channel)) else {
                    return Ok(());
                };
                let to_say = discord
                    .channels
                    .get(&channel)
                    .map(|channel| &channel.to_say);
                let Some(say) = to_say.and_then(|to_say| to_say.first()) else {
                    return Ok(());
                };
                (discord.account, say.clone())
            };
            match self.say(channel, me, &say).await {
                Ok(()) => {}
                Err(error) if error.is_lasting() => {
                    if !self.still_reads(&*self.api().await?, channel).await? {
                        return Ok(());
                    }
                    // The place is gone, or takes nothing.
                    tracing::warn!(%channel, %error, "could not say that the bot can't answer");
                }
                Err(error) => return Err(error),
            }
            self.change_channel(channel, |channel| {
                channel.to_say.retain(|other| *other != say)
            });
        }
    }

    async fn say(&self, channel: ChannelId, me: AccountId, say: &Say) -> Result<(), Refused> {
        let Say {
            ask,
            what,
            after,
            of_lead,
        } = say;
        let api = self.api().await?;
        let place = ask.thread.unwrap_or(channel);
        let text = what.to_string();
        let is_said = |message: &Message| {
            let to = message.referenced_message.as_ref().map(|to| to.id);
            message.author.id == me
                && to == Some(ask.message)
                && match after {
                    Some(after) => message.id > *after,
                    None => !of_lead && what.is_for_an_answer() || message.content == text,
                }
        };
        let newest = api.messages(place, /*before*/ None).await?;
        if newest.iter().any(is_said) || !self.may_still_ask(channel, ask) {
            return Ok(());
        }
        // An @ gets one sentence for an answer at most, and each other once,
        // but how work ended for each work whose turn began.
        let nonce = match (what.is_for_an_answer(), after) {
            (true, _) => ask.message.to_string(),
            (false, None) => format!("{}-{}", ask.message, *what as u8),
            (false, Some(after)) => format!("{after}+{}", *what as u8),
        };
        let post = Post::plain(what.to_string(), nonce);
        let place = Place {
            channel: place,
            reply_to: Some(ask.message),
        };
        Ok(self.post(&api, channel, place, &post).await?)
    }

    /// Posts `post` in `place`, which is `channel` or a thread of it, and
    /// notes whether the bot may write there: if not, only Rho can show it.
    pub(super) async fn post(
        &self,
        api: &Api,
        channel: ChannelId,
        place: Place,
        post: &Post,
    ) -> Result<(), ApiError> {
        self.post_result(channel, place, post, api.post(place, post).await)
    }

    pub(super) fn post_result<T>(
        &self,
        channel: ChannelId,
        place: Place,
        post: &Post,
        sent: Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let permission = match place.channel == channel {
            true => "Send Messages",
            false => "Send Messages in Threads",
        };
        {
            let mut state = self.state();
            let State { record, live } = &mut *state;
            // It may have been removed meanwhile.
            let is_added = |discord: &Discord| discord.channels.contains_key(&channel);
            match &sent {
                Ok(_) if live.unwritable.get(&channel) == Some(&permission) => {
                    live.unwritable.remove(&channel);
                }
                // With a file, that may be what it may not send.
                Err(ApiError::NotAllowed)
                    if post.whole.is_none() && record.discord().is_ok_and(is_added) =>
                {
                    live.unwritable.insert(channel, permission);
                }
                Ok(_) | Err(_) => {}
            }
        }
        self.publish();
        sent
    }
}

#[cfg(test)]
#[path = "answering_tests.rs"]
mod tests;
