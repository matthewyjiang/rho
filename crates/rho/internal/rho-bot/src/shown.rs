//! The bot as clients see it.

use rho_gateways::discord::ids::{AccountId, ApplicationId};
use rho_protocol::{
    Bot, BotAccount, BotApprovalSetting, BotChannel, BotDiscord, BotEntry, BotFolder, BotLevel,
    BotServer, SessionId,
};

use super::{
    folders,
    record::{self, Account},
    service::{Bots, Live, State, Why, HISTORY},
};
use rho_other_agents::control_chars::{escape_controls, LineBreaks};

/// What the link asks for on a server: add reactions, see channels, send
/// messages, in threads too, attach files and read the history.
const PERMISSIONS: u64 = 1 << 6 | 1 << 10 | 1 << 11 | 1 << 15 | 1 << 16 | 1 << 38;

/// The longest a name is shown and kept, in characters.
//
// Discord's own limit for a channel's or a server's; an account's is 32.
pub(super) const NAME_CHARS: usize = 100;

/// `name`, which someone chose, on one line and with nothing that
/// steers a terminal.
pub(super) fn cleaned(name: &str) -> String {
    let name: String = name.trim().chars().take(NAME_CHARS).collect();
    escape_controls(&name, LineBreaks::Escape)
}

fn invite(application: ApplicationId) -> String {
    format!("https://discord.com/oauth2/authorize?client_id={application}&scope=bot&permissions={PERMISSIONS}")
}

impl record::Discord {
    /// The owner, and whoever has a level in `channel`, by name.
    pub(super) fn accounts(&self, channel: &record::Channel) -> Vec<BotAccount> {
        let mut owner =
            BotAccount::new(self.owner.id.to_string(), &self.owner.name, BotLevel::Work);
        owner.owner = true;
        let mut others: Vec<_> = channel
            .accounts
            .iter()
            .map(|(id, account)| shown_account(*id, account))
            .collect();
        others.sort_by(|left, right| left.name.cmp(&right.name));
        others.insert(0, owner);
        others
    }
}

pub(super) fn shown_account(id: AccountId, account: &Account) -> BotAccount {
    let mut shown = BotAccount::new(id.to_string(), &account.name, account.level.into());
    shown.bot = account.bot;
    shown
}

impl Bots {
    /// The bot as it stands.
    pub fn shown(&self) -> BotEntry {
        let state = self.state();
        let State { record, live } = &*state;
        let on_discord = |discord| self.shown_discord(discord, live);
        let bot = record.bot.as_ref().map(|bot| {
            let discord = bot.discord.as_ref().map(on_discord);
            let chat = bot.chat.clone().map(SessionId::new);
            let mut shown =
                Bot::new(&bot.name, bot.face, chat, discord).at_place(bot.place.clone());
            if let Some(look) = bot.look.as_ref().filter(|look| look.is_object()) {
                shown.look = serde::Deserialize::deserialize(look).ok();
            }
            shown
        });
        let removal_waits = record.removal.as_ref();
        let removal_waits = removal_waits.and_then(|_| live.removal_failed.clone());
        BotEntry::new(self.bot_id(), bot, removal_waits)
    }

    fn shown_discord(&self, discord: &record::Discord, live: &Live) -> BotDiscord {
        let mut shown = BotDiscord::new(
            discord.application.to_string(),
            &discord.owner.name,
            invite(discord.application),
        );
        shown.connection = live.shown_connection(discord);
        shown.picture_waits = discord.upload.as_ref().map(|upload| upload.reason());
        shown.servers = live
            .servers
            .iter()
            .map(|(id, server)| BotServer::new(id.to_string(), &server.name))
            .collect();
        shown
            .servers
            .sort_by(|left, right| left.name.cmp(&right.name));
        shown.channels = discord
            .channels
            .iter()
            .map(|(id, channel)| {
                let server = BotServer::new(channel.server.id.to_string(), &channel.server.name);
                let mut shown =
                    BotChannel::new(id.to_string(), &channel.name, server, self.folder(*id));
                let approval = |of: &record::Approval| {
                    Some(BotApprovalSetting::new(of.required, of.revision.clone()))
                };
                shown.work_approval = approval(&channel.work_approval);
                shown.post_approval = approval(&channel.post_approval);
                shown.default_mode = Some(channel.default_mode.get().into());
                shown.shell_access = Some(channel.shell_access);
                shown.web_access = Some(channel.web_access);
                shown.accounts = discord.accounts(channel);
                shown.can_read = channel
                    .can_read
                    .iter()
                    .map(|path| self.shown_folder(path))
                    .chain(
                        channel
                            .can_read_there
                            .iter()
                            .map(|folder| folder.shown(self.0.find)),
                    )
                    .collect();
                match live.unreadable.get(id) {
                    None => shown.lacks = live.unwritable.get(id).map(|&lacks| lacks.to_owned()),
                    Some(Why::Missing) => shown.missing = true,
                    Some(Why::NoHistory) => shown.lacks = Some(HISTORY.to_owned()),
                }
                let talk = channel.talk.as_ref();
                shown.session = talk.map(|talk| SessionId::new(talk.session.clone()));
                shown
            })
            .collect();
        shown.channels.sort_by(|left, right| {
            (&left.server.name, &left.name).cmp(&(&right.server.name, &right.name))
        });
        shown
    }

    fn shown_folder(&self, path: &std::path::Path) -> BotFolder {
        BotFolder::new(path.to_path_buf(), self.lead_of(path))
    }

    /// The name of the lead whose folder `path` is, if it is one's.
    pub(super) fn lead_of(&self, path: &std::path::Path) -> Option<String> {
        folders::is_lead(path, &self.0.rho_home).then(|| {
            (self.0.lead_name)(path).unwrap_or_else(|| rho_other_agents::paths::dir_name(path))
        })
    }
}
