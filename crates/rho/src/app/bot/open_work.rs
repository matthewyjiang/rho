//! What a channel's session may do with the work it had started, until it is
//! told how that ended: see how it goes, and stop it. The record names that
//! work, so no other session is in reach, nor what one says or why it failed.

use super::{
    ids::ChannelId,
    record::{Ask, Level},
    service::{Bots, Refused},
    work::{Started, Told},
};

/// The most characters of a task that tell one work from another.
const TASK_CHARS: usize = 100;

impl Started {
    fn state(&self) -> &'static str {
        match (&self.over, self.stop, self.told) {
            (Some(_), ..) => "ended; you are told how next",
            (None, true, _) => "being stopped",
            (None, false, Told::Yes) => "at work",
            (None, false, Told::Not | Told::Sending) => "waiting to begin",
        }
    }
}

impl Bots {
    /// The work of `channel` whose end wasn't told yet, for its session.
    pub(super) fn open_work(&self, channel: ChannelId) -> Result<String, Refused> {
        let state = self.state();
        let added = state.record.discord()?.channels.get(&channel);
        let works = &added.ok_or(Refused::NotAdded)?.works;
        let lines: Vec<_> = works
            .iter()
            .map(|started| {
                let task: String = started.work.task.chars().take(TASK_CHARS).collect();
                format!("{}: {}. Task: {task:?}", started.session, started.state())
            })
            .collect();
        Ok(match lines.is_empty() {
            true => "No work is open. How each ended was told here.".to_owned(),
            false => lines.join("\n"),
        })
    }

    /// Has the work of `session` stopped, which `ask` in `channel` wants.
    /// Whoever may start work there may stop any of it.
    pub(super) fn stop_work(
        &self,
        channel: ChannelId,
        ask: &Ask,
        session: &str,
    ) -> Result<(), Refused> {
        self.change(|record, _| {
            let discord = record.discord_mut()?;
            if ask.level.min(discord.level(channel, ask.asker)) != Level::Work {
                return Err(Refused::MayNotStart);
            }
            let added = discord.channels.get_mut(&channel);
            let added = added.ok_or(Refused::NotAdded)?;
            added.live_request(ask)?;
            let mut works = added.works.iter_mut();
            let started = works.find(|it| it.session == session && it.over.is_none());
            started.ok_or(Refused::NoOpenWork)?.stop = true;
            Ok(())
        })
    }

    /// Resolves once the work of `session` is to stop.
    pub(crate) async fn stop_wanted(&self, session: &str) {
        loop {
            // Before the look, so no change after it is missed.
            let changed = self.changed();
            if self.work_of(session).is_ok_and(|on| on.stop) {
                return;
            }
            changed.await;
        }
    }
}

#[cfg(test)]
#[path = "open_work_tests.rs"]
mod tests;
