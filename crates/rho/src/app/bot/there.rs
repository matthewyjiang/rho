//! Folders on linked machines that the bot reads for a channel. The person's
//! list here says which; the machine a folder is on says, for each call, what
//! the link lets this one read (`lent` there).

use rho_gateways::discord::ids::ChannelId;
use std::{path::Path, time::Duration};

use rho_protocol::{
    methods, BotFolder, BotLinkedFolderParams, BotLinkedFolderResponse, BotLinkedReadParams,
    BotLinkedReadResponse, BotLinkedWork, BotReadTool, ClientError, DaemonFeature, DaemonId,
    DaemonIdentity, ErrorCode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    approvals::{self, There},
    lent::stays_inside,
    service::{Bots, Refused},
    session::ChannelSession,
    work::{not_a_project, Project},
};
use crate::app::mesh::{
    reach::MeshReach,
    supervisor::{LinkUnavailable, Links, PeerLink},
};
use rho_other_agents::permission::PermissionMode;

/// How long a linked machine may take to answer.
//
// As long as session control waits for one (`session_control::router`).
pub(super) const PATIENCE: Duration = Duration::from_secs(10);

/// The longest path a linked machine may name for work, in bytes: Linux's
/// limit. It is in the question, which has to show what it asks.
const LONGEST_PATH: usize = 4096;

/// A folder on a linked machine that the bot may read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FolderThere {
    /// The machine, by the name it had when the folder was allowed.
    pub(super) machine: DaemonIdentity,
    /// As that machine writes it, so nothing here takes it apart by this
    /// system's rules.
    pub(super) path: String,
    /// The same from `~`, as a person there writes it: they may take it off
    /// by either.
    pub(super) shown: String,
    pub(super) lead: Option<String>,
}

/// A read that names a folder on a linked machine.
pub(crate) struct ReadThere {
    folder: FolderThere,
    /// What the model named.
    asked: String,
    /// The same, relative to the folder.
    path: Option<String>,
    tool: BotReadTool,
    arguments: Map<String, Value>,
}

/// Why a linked machine gave no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    Unlinked,
    /// It is off, asleep or away.
    Away,
    TimedOut,
    /// Its Rho doesn't have the call.
    TooOld,
    /// It refused the call, or failed, for this reason of its own. Only for
    /// this machine's person ([`said_there`]), never for a channel.
    Refused(String),
}

/// Why no work can start on a linked machine now.
#[derive(Debug)]
pub(crate) enum NoStart {
    NoAnswer(NoAnswer),
    /// Something else took the folder's place.
    FolderElse,
    /// For this reason, a sentence of ours.
    NotThere(String),
}

fn links() -> Option<&'static Links> {
    MeshReach::get().map(|reach| &reach.links)
}

/// The live link to `machine`, whose Rho has the calls for a bot.
pub(crate) fn link_to(machine: &DaemonId) -> Result<PeerLink, NoAnswer> {
    // As it starts, this Rho doesn't know its links yet.
    let links = links().ok_or(NoAnswer::Away)?;
    let known = links.lookup(machine.as_str());
    let known = known.map_err(|_| NoAnswer::Away)?;
    known.ok_or(NoAnswer::Unlinked)?;
    let link = links.link(machine).map_err(|why| match why {
        LinkUnavailable::NotLinked(_) | LinkUnavailable::Unlinked { .. } => NoAnswer::Unlinked,
        LinkUnavailable::NeedsUpdate { .. } => NoAnswer::TooOld,
        LinkUnavailable::Connecting { .. }
        | LinkUnavailable::NotDialed { .. }
        | LinkUnavailable::Asleep { .. }
        | LinkUnavailable::Stopped { .. }
        | LinkUnavailable::Away { .. }
        | LinkUnavailable::Unreachable { .. }
        | LinkUnavailable::NotReadYet => NoAnswer::Away,
    })?;
    let features = link.client.daemon_features();
    if !features.contains(&DaemonFeature::LinkedBot) {
        return Err(NoAnswer::TooOld);
    }
    Ok(link)
}

/// The live link to `machine` for work approved to run in `mode` in `folder`
/// there, which that machine resolved. That machine says now whether it still
/// can start: a path here can't tell, and one that fell asleep without a word
/// looks connected for a minute or more.
pub(crate) async fn link_for_work(
    There { machine, shown }: &There,
    folder: &Path,
    mode: PermissionMode,
) -> Result<PeerLink, NoStart> {
    // As it was approved, not as that machine words it by now.
    let shown = approvals::shown(shown);
    let params = BotLinkedFolderParams::new(folder);
    let asked = ask::<methods::BotLinkedFolderAsked>(&machine.id, &params).await;
    let there = match asked.map_err(NoStart::NoAnswer)? {
        BotLinkedFolderResponse::Allowed(there) if there.path == folder => there,
        BotLinkedFolderResponse::Allowed(_) => return Err(NoStart::FolderElse),
        // Gone, or away for now, as a drive can be.
        BotLinkedFolderResponse::NotReadable => {
            let why = format!("{} can't open {shown} now", machine.name);
            return Err(NoStart::NotThere(why));
        }
        _ => {
            let why = format!("{} lets this machine start no work there", machine.name);
            return Err(NoStart::NotThere(why));
        }
    };
    match there.work {
        BotLinkedWork::Possible { mode: now } if !still_runs(mode, now) => {
            let why = format!(
                "{} can't run this in {} any more",
                machine.name,
                mode.label()
            );
            Err(NoStart::NotThere(why))
        }
        BotLinkedWork::Possible { .. } => link_to(&machine.id).map_err(NoStart::NoAnswer),
        work => Err(NoStart::NotThere(no_work(&work, &machine.name, &shown))),
    }
}

/// Whether work approved in `mode` may start on a machine that says `now` of
/// it. Only one that said Auto got work looser than Supervised, and its
/// sessions could open so even where it would say Supervised now.
fn still_runs(mode: PermissionMode, now: rho_protocol::PermissionMode) -> bool {
    mode == PermissionMode::Supervised || now == PermissionMode::Auto.into()
}

/// Why no work can start in `folder` on `machine`, which says `work` of it.
fn no_work(work: &BotLinkedWork, machine: &str, folder: &str) -> String {
    match work {
        BotLinkedWork::NoRepository => not_a_project(folder),
        BotLinkedWork::NoWorktrees => {
            format!("{machine} lets this machine work in certain folders only, so no work can start there")
        }
        _ => format!("no work can start in {folder}"),
    }
}

async fn ask<M: methods::Method>(
    machine: &DaemonId,
    params: &M::Params,
) -> Result<M::Result, NoAnswer> {
    let link = link_to(machine)?;
    match tokio::time::timeout(PATIENCE, link.client.request::<M>(params)).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(ClientError::Rpc { error, .. }))
            if error.error_code() == Some(ErrorCode::DaemonStopping) =>
        {
            Err(NoAnswer::Away)
        }
        Ok(Err(ClientError::Rpc { error, .. })) => {
            tracing::warn!(%error, %machine, "a linked machine refused the bot's call");
            Err(NoAnswer::Refused(error.message))
        }
        Ok(Err(_)) => Err(NoAnswer::Away),
        Err(_) => Err(NoAnswer::TimedOut),
    }
}

impl FolderThere {
    /// What its person calls the machine now.
    fn machine_name(&self) -> String {
        links()
            .and_then(|links| links.find(self.machine.id.as_str()))
            .map_or_else(|| self.machine.name.clone(), |machine| machine.name)
    }

    pub(super) fn shown(&self) -> BotFolder {
        let machine = DaemonIdentity::new(self.machine.id.clone(), self.machine_name());
        BotFolder::new(self.path.clone().into(), self.lead.clone()).on(machine)
    }

    /// How the model names it.
    pub(super) fn named(&self) -> String {
        format!("{}:{}", self.machine_name(), self.path)
    }

    /// Whether `folder` on `machine` is in this one.
    pub(super) fn holds(&self, machine: &DaemonId, folder: &Path) -> bool {
        self.machine.id == *machine && self.relative(&folder.to_string_lossy()).is_some()
    }

    /// What `path`, on the same machine, is relative to this folder: `None`
    /// if it isn't in it, `Some(None)` for the folder itself.
    fn relative(&self, path: &str) -> Option<Option<String>> {
        // Windows takes either slash, and its drives in either case, and a
        // model writes them so.
        let is_windows = self.path.contains('\\');
        let written = |path: &str| match (is_windows, path.split_once(':')) {
            (false, _) => path.to_owned(),
            (true, None) => path.replace('\\', "/"),
            (true, Some((drive, rest))) => {
                format!("{}:{}", drive.to_ascii_uppercase(), rest.replace('\\', "/"))
            }
        };
        let path = written(path);
        // Whoever asks may write it from `~`, and the model after them.
        [&self.path, &self.shown].into_iter().find_map(|folder| {
            let rest = path.strip_prefix(&written(folder))?;
            match rest.strip_prefix('/') {
                None if rest.is_empty() => Some(None),
                None => None,
                Some(rest) => {
                    let rest = rest.trim_matches('/');
                    Some((!rest.is_empty()).then(|| rest.to_owned()))
                }
            }
        })
    }
}

impl Bots {
    /// The folders on linked machines that `channel` may read now.
    pub(super) fn folders_there(&self, channel: ChannelId) -> Vec<FolderThere> {
        let state = self.state();
        let discord = state.record.discord().ok();
        discord
            .and_then(|discord| Some(discord.channels.get(&channel)?.can_read_there.clone()))
            .unwrap_or_default()
    }

    /// The folder on a linked machine that `channel` may read and `asked`, a
    /// model's `machine:path`, is in, and what that is relative to it.
    fn folder_there(
        &self,
        channel: ChannelId,
        asked: &str,
    ) -> Option<(FolderThere, Option<String>)> {
        let (machine, path) = asked.split_once(':')?;
        let folders = self.folders_there(channel).into_iter();
        folders
            .filter(|folder| folder.machine_name().eq_ignore_ascii_case(machine))
            .filter_map(|folder| Some((folder.relative(path)?, folder)))
            .map(|(path, folder)| (folder, path))
            .max_by_key(|(folder, _)| folder.path.len())
    }

    /// Where work in `asked` would run, if that names a folder on a linked
    /// machine that `channel` may read.
    pub(super) async fn project_there(
        &self,
        channel: ChannelId,
        asked: &str,
    ) -> Option<Result<Project, Refused>> {
        let (folder, _) = self.folder_there(channel, asked)?;
        let (_, path) = asked.split_once(':')?;
        let params = BotLinkedFolderParams::new(path);
        let answer = ask::<methods::BotLinkedFolderAsked>(&folder.machine.id, &params).await;
        let name = folder.machine_name();
        let there = match answer {
            // A link may lead out of what the channel may read.
            Ok(BotLinkedFolderResponse::Allowed(there))
                if folder.relative(&there.path.to_string_lossy()).is_some() =>
            {
                there
            }
            Ok(_) => {
                let why = format!("{asked} is not in a folder allowed there");
                return Some(Err(Refused::Folder(why)));
            }
            Err(why) => return Some(Err(refused(why, &name))),
        };
        let bytes = there.path.as_os_str().len().max(there.shown.len());
        let why = match there.work {
            _ if bytes > LONGEST_PATH => {
                format!("the path of that folder on {name} has {bytes} bytes; work can start in one of at most {LONGEST_PATH}")
            }
            BotLinkedWork::Possible { mode } => match PermissionMode::try_from(mode) {
                Ok(mode) => {
                    let machine = DaemonIdentity::new(folder.machine.id, name);
                    let shown = there.shown;
                    return Some(Ok(Project {
                        folder: there.path,
                        there: Some(There { machine, shown }),
                        mode: Some(mode),
                    }));
                }
                Err(_) => format!("{name} would start work in a mode this Rho doesn't know"),
            },
            work => no_work(&work, &name, asked),
        };
        Some(Err(Refused::Folder(why)))
    }

    /// Whether work for `channel` may still start in `folder` on `machine`.
    pub(super) fn may_work_there(
        &self,
        channel: ChannelId,
        machine: &DaemonIdentity,
        folder: &Path,
    ) -> Result<(), Refused> {
        let is_in = |allowed: &FolderThere| allowed.holds(&machine.id, folder);
        if !self.folders_there(channel).iter().any(is_in) {
            let why = format!("the bot can't read there any more, on {}", machine.name);
            return Err(Refused::Folder(why));
        }
        match link_to(&machine.id) {
            Err(why @ NoAnswer::Unlinked) => Err(refused(why, &machine.name)),
            _ => Ok(()),
        }
    }

    /// Lets the bot read the folder `path` on `machine` for `channel`, or no
    /// longer, which needs no answer from there.
    pub(crate) async fn set_can_read_there(
        &self,
        channel: ChannelId,
        machine: &DaemonId,
        path: &Path,
        allowed: bool,
    ) -> Result<(), Refused> {
        if !allowed {
            return self.change(|record, _| {
                let discord = record.discord_mut()?;
                let channel = discord.channels.get_mut(&channel);
                let added = channel.ok_or(Refused::NotAdded)?;
                let can_read = &mut added.can_read_there;
                let before = can_read.len();
                can_read.retain(|folder| {
                    let is_named = [&folder.path, &folder.shown].map(Path::new).contains(&path);
                    folder.machine.id != *machine || !is_named
                });
                match can_read.len() == before {
                    true => Err(Refused::NotReadable),
                    false => {
                        added.invalidate_projects();
                        Ok(())
                    }
                }
            });
        }
        let identity = links().and_then(|links| links.find(machine.as_str()));
        let Some(identity) = identity else {
            return Err(refused(NoAnswer::Unlinked, "that machine"));
        };
        let params = BotLinkedFolderParams::new(path);
        let answer = ask::<methods::BotLinkedFolderAsked>(machine, &params).await;
        let name = &identity.name;
        let why = match answer.map_err(|why| refused(why, name))? {
            BotLinkedFolderResponse::Allowed(folder) => {
                let path = folder.path.to_string_lossy().into_owned();
                let folder = FolderThere {
                    machine: identity,
                    path,
                    shown: folder.shown,
                    lead: folder.lead,
                };
                return self.change(|record, _| {
                    let discord = record.discord_mut()?;
                    let channel = discord.channels.get_mut(&channel);
                    let can_read = &mut channel.ok_or(Refused::NotAdded)?.can_read_there;
                    can_read.retain(|other| {
                        (&other.machine.id, &other.path) != (&folder.machine.id, &folder.path)
                    });
                    can_read.push(folder);
                    Ok(())
                });
            }
            BotLinkedFolderResponse::SessionsOff => {
                format!(
                    "{name} lets this machine start no sessions there, so the bot can't read there"
                )
            }
            BotLinkedFolderResponse::OutsideLink => {
                format!("{name} lets this machine work in other folders only")
            }
            _ => format!("the bot can't read that folder on {name}"),
        };
        Err(Refused::Folder(why))
    }
}

/// What the person is told when `machine` gave no answer.
pub(crate) fn refused(why: NoAnswer, machine: &str) -> Refused {
    Refused::Folder(match why {
        NoAnswer::Unlinked => format!("{machine} is not linked with this one"),
        NoAnswer::Away | NoAnswer::TimedOut => format!("{machine} isn't connected"),
        NoAnswer::TooOld => format!("Rho on {machine} is too old for this; update it there"),
        NoAnswer::Refused(_) => format!("{machine} refused; its log says why"),
    })
}

impl ChannelSession {
    /// The read `arguments` ask of `tool`, if they name a folder on a linked
    /// machine that the channel may read. Whatever else they name is this
    /// machine's to refuse, in the same words.
    pub(crate) fn named_there(&self, tool: BotReadTool, arguments: &Value) -> Option<ReadThere> {
        let mut arguments = arguments.as_object()?.clone();
        let asked = arguments.remove("path")?.as_str()?.to_owned();
        let (folder, path) = self.bots().folder_there(self.channel_id(), &asked)?;
        Some(ReadThere {
            folder,
            path,
            asked,
            tool,
            arguments,
        })
    }

    /// Has `read` run where its folder is. Says what came of it, for the
    /// model.
    pub(crate) async fn read_there(
        &self,
        read: ReadThere,
        max_bytes: usize,
    ) -> Result<String, String> {
        let ReadThere {
            folder,
            asked,
            path,
            tool,
            arguments,
        } = read;
        let machine = folder.machine_name();
        let nothing = || format!("There is nothing you can read at '{asked}'.");
        let away = || format!("{machine} isn't connected.");
        let may_read = || {
            self.is_current()
                && self
                    .bots()
                    .folders_there(self.channel_id())
                    .contains(&folder)
        };
        if !may_read() || !path.as_deref().is_none_or(stays_inside) {
            return Err(nothing());
        }
        if self.is_silent(&folder.machine.id) {
            return Err(away());
        }
        let params = BotLinkedReadParams::new(
            folder.path.clone().into(),
            path,
            tool,
            arguments,
            max_bytes as u64,
        );
        let answer = ask::<methods::BotLinkedRead>(&folder.machine.id, &params).await;
        // Its person may have taken the folder off the list meanwhile.
        if !may_read() {
            return Err(nothing());
        }
        match answer {
            Ok(BotLinkedReadResponse::Read { content }) if tool == BotReadTool::ReadFile => {
                Ok(content)
            }
            Ok(BotLinkedReadResponse::Read { content }) => {
                Ok(format!("In {}:\n{content}", folder.named()))
            }
            Ok(BotLinkedReadResponse::BadArguments) => {
                Err("The arguments don't fit what is there.".to_owned())
            }
            Ok(BotLinkedReadResponse::TooSlow) => {
                Err(format!("That took too long on {machine}. Ask for less."))
            }
            Err(NoAnswer::TimedOut) => {
                self.went_silent(&folder.machine.id);
                Err(away())
            }
            Err(NoAnswer::Away) => Err(away()),
            Err(NoAnswer::TooOld) => Err(format!("Rho on {machine} is too old for this.")),
            Ok(_) | Err(NoAnswer::Unlinked | NoAnswer::Refused(_)) => Err(nothing()),
        }
    }
}

#[cfg(test)]
#[path = "there_tests.rs"]
mod tests;
