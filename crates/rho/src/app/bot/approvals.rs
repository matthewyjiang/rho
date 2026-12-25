//! The work the bot may start only once its person said yes in Rho. A
//! question is kept with all it asks, by the channel where someone asked, and
//! the private chat has each open (see
//! `daemon_host::sessions::bot_approvals`): it holds up no turn and outlasts
//! a restart. Rho does what was kept itself, so nothing that was not shown can
//! come of a yes.

use std::path::PathBuf;

use rho_protocol::{
    ApprovalAsk, ApprovalSource, Ask, BotAction, BotApproval, BotAsker, BotChannelName, BotWork,
    Operation,
};
use serde::{Deserialize, Serialize};

use super::{
    ids::{AccountId, ChannelId},
    record::{Channel, Discord, Level},
    service::{Bots, Refused},
};
use crate::{
    app::{machines_cli::shown_folder, self_questions::QuestionId},
    control_chars::{escape_controls, LineBreaks},
    paths::home_dir,
    permission::PermissionMode,
};

/// Work that waits for a yes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Approval {
    id: QuestionId,
    /// Who asked for it. It is withdrawn when they may ask for none any more.
    asker: AccountId,
    work: Work,
}

/// What a yes starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Work {
    pub(crate) folder: PathBuf,
    pub(crate) task: String,
    pub(crate) mode: PermissionMode,
}

impl Channel {
    /// `account` may ask for no work any more.
    pub(super) fn withdraw_work(&mut self, account: AccountId) {
        self.approvals.retain(|approval| approval.asker != account);
    }
}

impl Discord {
    /// `approval`, asked for in `channel`, as a client shows it.
    fn shown(&self, id: ChannelId, channel: &Channel, approval: &Approval) -> BotApproval {
        let account = channel.accounts.get(&approval.asker);
        let name = account.map_or(&self.owner.name, |account| &account.name);
        let place = BotChannelName::new(id.to_string(), shown(&channel.name));
        let asker = BotAsker::new(approval.asker.to_string(), shown(name), place);
        let work = &approval.work;
        let folder = shown_folder(&work.folder, home_dir().as_deref());
        let task = escape_controls(&work.task, LineBreaks::Keep);
        let work = BotWork::new(shown(&folder), task, work.mode.into());
        BotApproval::new(BotAction::StartWork(work), Some(asker))
    }
}

/// `text`, with all that would hide or reorder some of it written out. No
/// client has to.
fn shown(text: &str) -> String {
    escape_controls(text, LineBreaks::Escape)
}

/// How a question ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Allowed,
    Refused,
    /// Withdrawn, with no answer.
    Closed,
}

/// `approval` as every client shows it: one that doesn't know the kind has
/// only the reason, so that says all of it. The task is indented, so that no
/// line of it passes for one of Rho's.
pub(crate) fn approval_ask(approval: BotApproval) -> ApprovalAsk {
    let mut reason = String::new();
    if let (Some(asker), BotAction::StartWork(work)) = (&approval.asker, &approval.action) {
        reason = format!(
            "{} (account {}) asks for work in #{}.\nFolder: {}\n",
            asker.name, asker.id, asker.channel.name, work.folder
        );
        if let Ok(mode) = PermissionMode::try_from(work.mode) {
            reason += &format!("Runs in {}: {}\n", mode.label(), mode.description());
        }
        reason += "Task:";
        for line in work.task.lines() {
            reason += &format!("\n    {line}");
        }
    }
    ApprovalAsk {
        source: ApprovalSource::Rho,
        operation: Operation::Bot(approval),
        reason,
    }
}

/// What the bot asks for with `ask`, if it is the bot that asks: such a
/// request is only for its person, waits for days if need be, and is allowed
/// once or not at all.
pub(crate) fn asked_by_bot(ask: &Ask) -> Option<&BotApproval> {
    match ask {
        Ask::Approval(ApprovalAsk {
            operation: Operation::Bot(approval),
            ..
        }) => Some(approval),
        _ => None,
    }
}

/// The line that stays in the private chat once `approval` ended.
pub(crate) fn ended_line(approval: &BotApproval, ended: Ended) -> String {
    let who = approval.asker.as_ref().map_or("The bot", |it| &it.name);
    let what = match &approval.action {
        BotAction::StartWork(work) => format!("asked for work in {}", work.folder),
        // Rho makes only the kinds above.
        _ => "asked for something".to_owned(),
    };
    let how = match ended {
        Ended::Allowed => "approved",
        Ended::Refused => "refused",
        Ended::Closed => "closed",
    };
    format!("{who} {what}: {how}")
}

impl Bots {
    /// Asks the person whether `asker` gets `work`, which he asked for in
    /// `channel`.
    #[cfg_attr(not(test), expect(dead_code, reason = "the bot can't start work yet"))]
    pub(crate) fn ask_for_work(
        &self,
        channel: ChannelId,
        asker: AccountId,
        work: Work,
    ) -> Result<(), Refused> {
        self.change(|record, _| {
            let discord = record.discord_mut()?;
            // A level lowered from now on withdraws it.
            if discord.level(channel, asker) != Level::Work {
                return Err(Refused::MayNotStart);
            }
            let channel = discord.channels.get_mut(&channel);
            let channel = channel.ok_or(Refused::NotAdded)?;
            channel.approvals.push(Approval {
                id: QuestionId::generate(),
                asker,
                work,
            });
            Ok(())
        })
    }

    /// What waits for a yes, as a client shows it.
    pub(crate) fn open_approvals(&self) -> Vec<(QuestionId, BotApproval)> {
        let state = self.state();
        let discord = state.record.discord().into_iter();
        let shown = discord.flat_map(|discord| {
            discord.channels.iter().flat_map(|(id, channel)| {
                let approvals = channel.approvals.iter();
                approvals.map(|it| (it.id.clone(), discord.shown(*id, channel, it)))
            })
        });
        shown.collect()
    }

    /// The person answered question `id`. Returns whether it still waited:
    /// one may have been withdrawn meanwhile. It waits on if that can't be
    /// saved.
    //
    // A yes starts nothing yet, and nothing raises a question (see
    // `ask_for_work`). The work has to be kept here, in the same change.
    pub(crate) fn settle(&self, id: &QuestionId) -> Result<bool, Refused> {
        self.change(|record, _| {
            let mut waited = false;
            for channel in record.discord_mut()?.channels.values_mut() {
                let before = channel.approvals.len();
                channel.approvals.retain(|approval| approval.id != *id);
                waited |= channel.approvals.len() < before;
            }
            Ok(waited)
        })
    }
}

#[cfg(test)]
#[path = "approvals_tests.rs"]
mod tests;
