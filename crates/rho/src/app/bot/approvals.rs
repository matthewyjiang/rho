//! The work the bot may start only once its person said yes in Rho. A
//! question is kept with all it asks, by the channel where someone asked, and
//! the private chat has each open (see
//! `daemon_host::sessions::bot_approvals`): it holds up no turn and outlasts
//! a restart. Rho does what was kept itself, so nothing that was not shown can
//! come of a yes.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{MutexGuard, PoisonError},
};

use rho_protocol::{
    ApprovalAsk, ApprovalSource, Ask, BotAction, BotApproval, BotAsker, BotWork, DaemonId,
    DaemonIdentity, Operation, SessionId,
};
use serde::{Deserialize, Serialize};

use super::{
    ids::{AccountId, ChannelId},
    owed::Sentence,
    record::{Ask as AtAsk, Channel, Discord},
    service::{Bots, Refused},
    work::Started,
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
    /// The @ it is for. It is withdrawn when its asker may ask for none any
    /// more.
    ask: AtAsk,
    work: Work,
}

/// What a yes starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Work {
    /// As the machine it is on writes it.
    pub(crate) folder: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) there: Option<There>,
    pub(crate) task: String,
    pub(crate) mode: PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<super::handoff::Source>,
}

/// The linked machine that work is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct There {
    pub(crate) machine: DaemonIdentity,
    /// The folder, as a person there reads it.
    pub(super) shown: String,
}

/// The session that does approved work, for a client to open. Its machine is
/// named by its id, as its name may be another by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkSession {
    pub(crate) session: SessionId,
    /// The linked machine it is on, unless it is on this one.
    pub(crate) machine: Option<DaemonId>,
}

impl Work {
    /// `session`, which does it.
    pub(crate) fn done_in(&self, session: &str) -> WorkSession {
        WorkSession {
            session: SessionId::new(session),
            machine: self.there.as_ref().map(|there| there.machine.id.clone()),
        }
    }
}

impl Channel {
    /// A changed policy applies only to new live requests, never old ones.
    pub(super) fn invalidate_requests(&mut self) {
        self.live_requests.clear();
        self.handoffs.clear();
        self.invalidate_projects();
    }

    pub(super) fn invalidate_projects(&mut self) {
        self.direct_work.clear();
        self.approvals.clear();
        if let Some(answering) = self.answering.as_mut() {
            answering.wanted.clear();
        }
        self.invalidate_unstarted(/*account*/ None);
    }

    /// `account` may ask for no work any more.
    pub(super) fn withdraw_work(&mut self, account: AccountId) {
        self.live_requests.remove(&account);
        self.direct_work
            .retain(|pending| pending.ask.asker != account);
        self.invalidate_unstarted(Some(account));
        self.handoffs.retain(|pending| pending.ask.asker != account);
        let of = |approval: &Approval| approval.ask.asker == account;
        let approvals = std::mem::take(&mut self.approvals).into_iter();
        let (withdrawn, open): (Vec<_>, _) = approvals.partition(of);
        self.approvals = open;
        for approval in withdrawn {
            self.say(approval.ask, Sentence::NotApproved);
        }
        let answering = self.answering.as_mut();
        let answering = answering.filter(|answering| answering.ask.asker == account);
        if let Some(answering) = answering.filter(|answering| !answering.wanted.is_empty()) {
            answering.wanted.clear();
            let ask = answering.ask.clone();
            self.say(ask, Sentence::NotApproved);
        }
    }

    /// How many questions of `account` wait for an answer.
    pub(super) fn open_approvals_of(&self, account: AccountId) -> usize {
        let of = |approval: &&Approval| approval.ask.asker == account;
        self.approvals
            .iter()
            .chain(&self.direct_work)
            .filter(of)
            .count()
            + self
                .handoffs
                .iter()
                .filter(|it| it.ask.asker == account)
                .count()
    }

    /// Asks the person whether whoever wrote `ask` gets `work`.
    pub(super) fn ask_for(&mut self, ask: AtAsk, work: Work) {
        let id = QuestionId::generate();
        let queue = if work.source.as_ref().is_some_and(|source| !source.required) {
            &mut self.direct_work
        } else {
            &mut self.approvals
        };
        queue.push(Approval { id, ask, work });
    }
}

impl Discord {
    /// `work` that `ask` in `channel` is for, as a client shows it.
    pub(super) fn shown(
        &self,
        id: ChannelId,
        channel: &Channel,
        ask: &AtAsk,
        work: &Work,
    ) -> BotApproval {
        let mut asker = self.asker(id, channel, ask.asker);
        asker.name = shown(&asker.name);
        asker.channel.name = shown(&asker.channel.name);
        let folder = match &work.there {
            Some(there) => there.shown.clone(),
            None => shown_folder(&work.folder, home_dir().as_deref()),
        };
        let task = escape_controls(&work.task, LineBreaks::Keep);
        let mut asked = BotWork::new(shown(&folder), task, work.mode.into());
        if let Some(source) = &work.source {
            asked.request = Some(super::handoff::quoted(&source.text));
            asker.name = source.author.clone();
        }
        if let Some(there) = &work.there {
            asked = asked.on_machine(there.machine.clone());
        }
        BotApproval::new(BotAction::StartWork(asked), Some(asker))
    }
}

/// `text`, with all that would hide or reorder some of it written out. No
/// client has to.
pub(super) fn shown(text: &str) -> String {
    escape_controls(text, LineBreaks::Escape)
}

/// How a question ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Allowed,
    Refused,
    /// Withdrawn, or impossible by now, for this reason.
    Closed(String),
}

/// `approval` as every client shows it: one that doesn't know the kind has
/// only the reason, so that says all of it. The task is indented, so that no
/// line of it passes for one of Rho's. `here` is this machine's name.
pub(crate) fn approval_ask(approval: BotApproval, here: &str) -> ApprovalAsk {
    let mut reason = String::new();
    if let (Some(asker), BotAction::StartWork(work)) = (&approval.asker, &approval.action) {
        reason = format!(
            "{} (account {}) asks for work in #{}.\nFolder: {}\n",
            asker.name,
            asker.id,
            asker.channel.name,
            place(work, here)
        );
        if let Some(request) = &work.request {
            reason += &format!(
                "Channel {}. Original message (escaped): {request}\n",
                asker.channel.id
            );
        }
        if let Ok(mode) = PermissionMode::try_from(work.mode) {
            reason += &format!("Runs in {}: {}\n", mode.label(), mode.description());
        }
        // Others read it there.
        reason += &format!("How it went is told in #{}.\nTask:", asker.channel.name);
        for line in work.task.lines() {
            reason += &format!("\n    {line}");
        }
    }
    if let (
        Some(asker),
        BotAction::Handoff {
            lead,
            message,
            request,
            task,
            bot_id,
            ..
        },
    ) = (&approval.asker, &approval.action)
    {
        reason = format!("Send the proposed task to existing local lead {lead}?\nBot {bot_id}. Account {} in channel {}, message {}.\nThe lead keeps its permissions. No result goes back.\nOriginal message (escaped): {request}\nProposed task (escaped): {task}", asker.id, asker.channel.id, message);
    }
    ApprovalAsk {
        source: ApprovalSource::Rho,
        operation: Operation::Bot(approval),
        reason,
    }
}

/// The folder of `work` and the machine it is on, which is `here` unless it
/// says another. A linked machine can have the name of this one, and the
/// person must know which of both gets the work.
fn place(work: &BotWork, here: &str) -> String {
    let machine = work.machine.as_ref();
    let machine = machine.map_or_else(|| shown(here), |machine| linked_name(machine, here));
    format!("{} on {machine}", work.folder)
}

/// The name of the linked `machine` as its person reads it.
fn linked_name(machine: &DaemonIdentity, here: &str) -> String {
    let is_ours_too = machine.name.eq_ignore_ascii_case(here);
    let linked = if is_ours_too { " (linked)" } else { "" };
    format!("{}{linked}", shown(&machine.name))
}

/// The most characters of a linked machine's reason that are shown: each of
/// Rho's own is a sentence or two, and what a tool there wrote may follow.
const LONGEST_REASON: usize = 1_000;

/// `reason`, a linked `machine`'s own words for why it starts no work, for
/// this machine's person alone. It is on one line and said to be from there,
/// so that none of it passes for this Rho's.
pub(crate) fn said_there(machine: &DaemonIdentity, reason: &str, here: &str) -> String {
    let name = linked_name(machine, here);
    let all = reason.trim().chars().count();
    let kept: String = reason.trim().chars().take(LONGEST_REASON).collect();
    match all {
        0 => format!("{name} gave no reason."),
        1..=LONGEST_REASON => format!("{name}: {}", shown(&kept)),
        _ => format!(
            "{name}: {}… ({LONGEST_REASON} of {all} characters; the log has the rest)",
            shown(&kept)
        ),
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

/// The line that stays in the private chat once `approval` ended. `here` is
/// this machine's name.
pub(crate) fn ended_line(approval: &BotApproval, ended: &Ended, here: &str) -> String {
    let how = match ended {
        Ended::Allowed => "approved".to_owned(),
        Ended::Refused => "refused".to_owned(),
        Ended::Closed(why) => format!("closed, {why}"),
    };
    line(approval, &how, here)
}

/// The one that follows once the work of `approval` ended with no answer.
pub(super) fn stopped_line(approval: &BotApproval, had: Had, here: &str) -> String {
    let how = match had {
        Had::Begun => "stopped without an answer",
        Had::NotBegun => "not started",
    };
    line(approval, how, here)
}

/// Whether work that ended with no answer had begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Had {
    Begun,
    NotBegun,
}

fn line(approval: &BotApproval, how: &str, here: &str) -> String {
    let who = approval.asker.as_ref().map_or("The bot", |it| &it.name);
    let what = match &approval.action {
        BotAction::StartWork(work) => format!("asked for work in {}", place(work, here)),
        BotAction::Handoff { .. } => "asked to message the lead".to_owned(),
        // Rho makes only the kinds above.
        _ => "asked for something".to_owned(),
    };
    format!("{who} {what}: {how}")
}

impl Bots {
    /// What waits for a yes, as a client shows it.
    pub(crate) fn open_approvals(&self) -> Vec<(QuestionId, BotApproval)> {
        self.requests(/*required*/ true)
    }

    pub(crate) fn requests(&self, required: bool) -> Vec<(QuestionId, BotApproval)> {
        let state = self.state();
        let discord = state.record.discord().into_iter();
        let shown = discord.flat_map(|discord| {
            discord.channels.iter().flat_map(move |(id, channel)| {
                let approvals = if required {
                    &channel.approvals
                } else {
                    &channel.direct_work
                };
                let approvals = approvals.iter();
                approvals
                    .map(|it| {
                        (
                            it.id.clone(),
                            discord.shown(*id, channel, &it.ask, &it.work),
                        )
                    })
                    .chain(
                        channel
                            .handoffs
                            .iter()
                            .filter(move |it| {
                                it.source.required == required && it.source.current(channel)
                            })
                            .map(|it| (it.id.clone(), it.approval.clone())),
                    )
            })
        });
        shown.collect()
    }

    pub(crate) fn cancel_direct(&self, question: &QuestionId) {
        if let Ok(request) = self.claim_work(question, /*required*/ false) {
            let _ = request.refused();
        }
    }

    /// Why a question like `approval` was withdrawn.
    pub(crate) fn why_withdrawn(&self, approval: &BotApproval) -> String {
        let state = self.state();
        if matches!(approval.action, BotAction::Handoff { .. }) {
            return "the channel, its access or the designated lead changed".to_owned();
        }
        let is_there = |asker: &BotAsker| {
            let id = asker.channel.id.parse::<ChannelId>().ok()?;
            state.record.discord().ok()?.channels.get(&id)
        };
        match &approval.asker {
            Some(asker) if is_there(asker).is_some() => {
                format!("{} can't start work there any more", asker.name)
            }
            _ => "the bot is not in that channel any more".to_owned(),
        }
    }

    /// The person answers question `id`, which waits until the answer is
    /// carried out: with a yes, once the work's session is open.
    pub(crate) fn decide(&self, id: &QuestionId) -> Result<Deciding<'_>, Refused> {
        self.claim_work(id, /*required*/ true)
    }

    pub(crate) fn claim_work(
        &self,
        id: &QuestionId,
        required: bool,
    ) -> Result<Deciding<'_>, Refused> {
        let (channel, work) =
            {
                let state = self.state();
                let channels = &state.record.discord()?.channels;
                let waits =
                    channels.iter().find_map(|(channel, added)| {
                        let queue = if required {
                            &added.approvals
                        } else {
                            &added.direct_work
                        };
                        let asked = queue.iter().find(|approval| approval.id == *id)?;
                        if asked.work.source.as_ref().is_some_and(|source| {
                            !source.current(added) || source.required != required
                        }) {
                            return None;
                        }
                        Some((*channel, asked.work.clone()))
                    });
                waits.ok_or(Refused::NotAsked)?
            };
        if !self.deciding().insert(id.clone()) {
            return Err(Refused::Deciding);
        }
        Ok(Deciding {
            bots: self,
            id: id.clone(),
            channel,
            work,
        })
    }

    fn deciding(&self) -> MutexGuard<'_, HashSet<QuestionId>> {
        // Only ever inserted into and removed from whole.
        let deciding = self.0.deciding.lock();
        deciding.unwrap_or_else(PoisonError::into_inner)
    }
}

/// The person's answer to a question, while it is carried out: no other
/// counts meanwhile. Until one of its methods saved an end, the question
/// waits on.
pub(crate) struct Deciding<'a> {
    bots: &'a Bots,
    id: QuestionId,
    pub(crate) channel: ChannelId,
    pub(crate) work: Work,
}

impl Deciding<'_> {
    /// `session` does the work. `false` if the question was withdrawn
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// [`Refused::OtherWork`] if `session` does some already.
    pub(crate) fn started(&self, session: &str) -> Result<bool, Refused> {
        self.end(Some(session), |channel, Approval { ask, work, .. }| {
            channel.say(ask.clone(), Sentence::Approved);
            let started = Started::new(ask, work, session.to_owned());
            channel.works.push(started);
        })
    }

    /// Nothing starts, now or later. `false` as for [`Self::started`].
    pub(crate) fn refused(&self) -> Result<bool, Refused> {
        self.end(/*session*/ None, |channel, asked| {
            channel.say(asked.ask, Sentence::NotApproved)
        })
    }

    fn end(
        &self,
        session: Option<&str>,
        end: impl FnOnce(&mut Channel, Approval),
    ) -> Result<bool, Refused> {
        self.bots.change(|record, _| {
            let discord = record.discord_mut()?;
            if session.is_some_and(|session| discord.has_work_of(session)) {
                return Err(Refused::OtherWork);
            }
            let channel = discord.channels.get_mut(&self.channel);
            let Some(channel) = channel else {
                return Ok(false);
            };
            let is_it = |approval: &Approval| approval.id == self.id;
            if session.is_some()
                && self
                    .work
                    .source
                    .as_ref()
                    .is_some_and(|source| !source.current(channel))
            {
                return Ok(false);
            }
            let queue = if self
                .work
                .source
                .as_ref()
                .is_some_and(|source| !source.required)
            {
                &mut channel.direct_work
            } else {
                &mut channel.approvals
            };
            let Some(at) = queue.iter().position(is_it) else {
                return Ok(false);
            };
            let approval = queue.remove(at);
            end(channel, approval);
            Ok(true)
        })
    }
}

impl Drop for Deciding<'_> {
    fn drop(&mut self) {
        self.bots.deciding().remove(&self.id);
    }
}

#[cfg(test)]
#[path = "approvals_tests.rs"]
mod tests;
