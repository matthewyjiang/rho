//! What a channel's session may do with the work it had started, until it is
//! told how that ended: see how it goes, and stop it. The record names that
//! work, so no other session is in reach, nor what one says or why it failed.

use super::{
    record::Ask,
    service::{Bots, Refused},
    work::Told,
};
use rho_gateways::discord::ids::ChannelId;

/// The most characters of a task that tell one work from another.
const TASK_CHARS: usize = 100;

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
            discord.check_may_work(channel, ask)?;
            let added = discord.channels.get_mut(&channel);
            let added = added.ok_or(Refused::NotAdded)?;
            added.live_request(ask)?;
            let mut works = added.works.iter_mut();
            let started = works.find(|it| it.session == session && !it.end_is_settled());
            let started = started.ok_or(Refused::NoOpenWork)?;
            // Rho can end a turn there, but not keep the next from starting.
            if started.work.there.is_some() && started.told == Told::Sent {
                return Err(Refused::OnLinkedMachine);
            }
            started.stop = true;
            Ok(())
        })
    }

    /// It is settled how the work of `session` ends, so it takes no stop from
    /// here on. Whether it took one before: then whoever follows the work ends
    /// what it left. In one step, so that no stop is taken that nobody acts on.
    pub(crate) fn work_ends(&self, session: &str) -> bool {
        let mut state = self.state();
        let discord = state.record.discord_mut().ok();
        let started = discord.and_then(|discord| discord.started_mut(session));
        started.is_some_and(|started| {
            started.ending = true;
            started.stop
        })
    }

    /// The work of `session` ended, but that isn't recorded, as when it can't
    /// be saved or the next Rho goes on with it: it takes a stop again.
    pub(crate) fn work_goes_on(&self, session: &str) {
        let mut state = self.state();
        let discord = state.record.discord_mut().ok();
        if let Some(started) = discord.and_then(|discord| discord.started_mut(session)) {
            started.ending = false;
        }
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
