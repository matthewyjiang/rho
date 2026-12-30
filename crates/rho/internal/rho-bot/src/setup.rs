//! Adding a bot, signing in as one on Discord, and choosing its channels, who may ask in them and
//! what it may read for them.

use rho_gateways::discord::ids::{AccountId, ChannelId};
use rho_gateways::discord::{
    api::{Api, ApiError},
    wire::{Application, User},
};
use std::{collections::BTreeMap, path::Path, str::FromStr, sync::Arc};

use rho_protocol::{
    BotAccount, BotAddParams, BotFace, BotLevel, BotLook, BotServer, BotSetParams, BotState,
    BotVisibleChannel, SecretValue,
};

use super::{
    folders,
    modes::DefaultMode,
    picture::Upload,
    picture_file,
    record::{Account, Bot, Channel, Discord, Level, Owner, Server},
    service::{Bots, Live, Refused},
    shown::{cleaned, shown_account, NAME_CHARS},
};
use rho_other_agents::{permission::PermissionMode, read_worker::read_off_workers};

/// The credential-store account that holds the bot's token.
pub(super) const TOKEN: &str = "discord:bot-token";

/// The id `text` names.
pub fn id<T: FromStr>(text: &str) -> Result<T, Refused> {
    text.parse().map_err(|_| Refused::Id(cleaned(text)))
}

/// The bot of `app` and the one person who owns it.
fn of_one_person(app: &Application) -> Result<(&User, Owner), Refused> {
    match (&app.bot, &app.owner, &app.team) {
        (Some(account), Some(owner), None) => {
            let name = cleaned(&owner.username);
            Ok((account, Owner { id: owner.id, name }))
        }
        _ => Err(Refused::Team),
    }
}

/// `name` as a bot can have it.
fn name_of_bot(name: &str) -> Result<String, Refused> {
    match name.trim().chars().count() {
        0 => Err(Refused::NoName),
        1..=NAME_CHARS => Ok(cleaned(name)),
        chars => Err(Refused::LongName(chars)),
    }
}

/// `face`, unless it is one this Rho can't draw.
fn known(face: BotFace) -> Result<BotFace, Refused> {
    match face {
        BotFace::Unknown => Err(Refused::UnknownFace),
        face => Ok(face),
    }
}

impl Bots {
    fn discord_api(&self, token: SecretValue) -> Result<Api, ApiError> {
        Api::new(
            self.0.discord.hosts.clone(),
            token,
            self.0.discord.upgrade,
            self.0.discord.version,
        )
    }

    pub(super) fn token_key(&self) -> String {
        match self.root() {
            crate::paths::BotRoot::Legacy => TOKEN.to_owned(),
            crate::paths::BotRoot::Named(id) => format!("{TOKEN}:{id}"),
        }
    }

    /// Adds a bot that lives in Rho alone.
    pub fn add(&self, params: &BotAddParams) -> Result<BotState, Refused> {
        let face = params.look.as_ref().map_or(params.face, BotLook::face);
        let mut bot = Bot::new(
            name_of_bot(&params.name)?,
            known(face)?,
            self.id(),
            self.0.unix_ms,
        );
        bot.look = params.look.as_ref().map(|look| serde_json::json!(look));
        let picture = self.stage_picture(params.look.as_ref(), params.picture.as_ref())?;
        bot.picture = picture.as_ref().map(picture_file::Staged::id);
        let directory = self.directory();
        let _creating = directory
            .as_ref()
            .map(|d| d.creating.try_read())
            .transpose()
            .map_err(|_| Refused::Creating)?;
        self.change(|record, live| {
            record.refuse_while_removing(live)?;
            if let Some(bot) = &record.bot {
                return Err(Refused::AnotherBot(bot.name.clone()));
            }
            record.bot = Some(bot);
            Ok(())
        })?;
        if let Some(picture) = picture {
            picture.keep();
        }
        Ok(self.shown())
    }

    pub fn set(&self, params: &BotSetParams) -> Result<(), Refused> {
        if params.on_discord && params.picture.is_none() {
            return Err(Refused::Picture(
                "updating Discord requires a picture".into(),
            ));
        }
        let picture = self.stage_picture(params.look.as_ref(), params.picture.as_ref())?;
        let name = params.name.as_deref().map(name_of_bot).transpose()?;
        let face = params
            .look
            .as_ref()
            .map(BotLook::face)
            .or(params.face)
            .map(known)
            .transpose()?;
        self.change(|record, _| {
            let bot = record.bot.as_mut().ok_or(Refused::NoBot)?;
            if let Some(name) = name {
                bot.name = name;
            }
            if let Some(face) = face {
                bot.picture = picture.as_ref().map(picture_file::Staged::id);
                if params.on_discord {
                    let discord = bot.discord.as_mut().ok_or(Refused::NotOnDiscord)?;
                    discord.upload.get_or_insert(Upload::Pending).request();
                } else if let Some(discord) = &mut bot.discord {
                    discord.upload = None;
                }
                bot.face = face;
                bot.look = params.look.as_ref().map(|look| serde_json::json!(look));
            }
            if params.place.is_some() {
                bot.place.clone_from(&params.place);
            }
            Ok(())
        })?;
        if let Some(picture) = picture {
            picture.keep();
        }
        Ok(())
    }

    fn stage_picture(
        &self,
        look: Option<&BotLook>,
        picture: Option<&rho_protocol::BotPicture>,
    ) -> Result<Option<picture_file::Staged>, Refused> {
        match (look, picture) {
            (_, None) => Ok(None),
            (None, Some(_)) => Err(Refused::Picture("a bot picture requires a look".into())),
            (Some(_), Some(png)) => picture_file::stage(&self.0.identity, png).map(Some),
        }
    }

    /// Signs in as the bot of `token`. That of the bot this machine has
    /// replaces its token, and keeps its channels. A machine without a bot
    /// gets one, called what it is on Discord.
    pub async fn add_discord(&self, token: &SecretValue) -> Result<BotState, Refused> {
        self.sign_in(token, /*creating*/ false, || Ok(())).await
    }

    pub(super) async fn sign_in(
        &self,
        token: &SecretValue,
        creating: bool,
        register: impl FnOnce() -> Result<(), Refused>,
    ) -> Result<BotState, Refused> {
        let _signing = self.signing().await?;
        let _uploading = self.0.uploading.lock().await;
        self.change(|record, live| {
            record.refuse_while_removing(live)?;
            match &record.bot {
                Some(bot) if creating => Err(Refused::AnotherBot(bot.name.clone())),
                None if !creating && self.0.directory.get().is_some() => Err(Refused::NoBot),
                _ => Ok(()),
            }
        })?;
        let token = token.expose().trim();
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(Refused::NotAToken);
        }
        let token = SecretValue::new(token);
        let api = self.discord_api(token.clone())?;
        let app = api.application().await?;
        let (account, owner) = of_one_person(&app)?;
        if let Some(Bot {
            name,
            discord: Some(discord),
            ..
        }) = &self.state().record.bot
        {
            if discord.application != app.id {
                return Err(Refused::AnotherBot(name.clone()));
            }
        }
        let claim = self.claim(app.id)?;
        api.turn_on_text(&app).await?;
        let credentials = Arc::clone(&self.0.credentials);
        let key = self.token_key();
        read_off_workers(move || credentials.set_secret(&key, token.expose()))
            .await
            .and_then(|saved| saved)
            .map_err(|error| Refused::NotSaved(error.to_string()))?;
        let saved = self.change(|record, _| {
            let bot = record.bot.get_or_insert_with(|| {
                Bot::new(
                    cleaned(&account.username),
                    BotFace::default(),
                    self.id(),
                    self.0.unix_ms,
                )
            });
            let discord = bot.discord.get_or_insert_with(|| Discord {
                upload: None,
                application: app.id,
                account: account.id,
                owner: owner.clone(),
                channels: BTreeMap::new(),
            });
            discord.is_of(owner);
            if let Some(upload) = &mut discord.upload {
                upload.request();
                return Ok(None);
            }
            Ok((account.bot
                && discord.account == account.id
                && (bot.look.is_none() || bot.picture.is_some()))
            .then_some((bot.face, bot.picture)))
        });
        if saved.is_err() && self.state().record.discord().is_err() {
            // Or it would be of a bot nobody can remove.
            let credentials = Arc::clone(&self.0.credentials);
            let key = self.token_key();
            let _ = read_off_workers(move || credentials.delete_secret(&key)).await;
        }
        let face = saved?;
        claim.keep();
        register()?;
        let api = Arc::new(api);
        self.state().live = Live {
            api: Some(Arc::clone(&api)),
            ..Live::default()
        };
        self.publish();
        self.0.signed_in.notify_one();
        // Keep the sign-in lock through the optional write. Neither a new
        // token nor a removal can supersede this association in between.
        if let Some((face, picture)) = face {
            let current = || {
                self.state().record.bot.as_ref().is_some_and(|bot| {
                    bot.picture == picture
                        && (picture.is_some() || bot.look.is_none() && bot.face == face)
                })
            };
            let kept = picture.and_then(|id| picture_file::read(&self.0.identity, id).ok());
            let png: Option<&[u8]> = match face {
                _ if picture.is_some() => kept.as_deref(),
                BotFace::Chat => Some(include_bytes!("faces/chat.png")),
                BotFace::Cat => Some(include_bytes!("faces/cat.png")),
                BotFace::Bunny => Some(include_bytes!("faces/bunny.png")),
                BotFace::Cloud => Some(include_bytes!("faces/cloud.png")),
                BotFace::Shield => Some(include_bytes!("faces/shield.png")),
                BotFace::Sprout => Some(include_bytes!("faces/sprout.png")),
                _ => None,
            };
            let picture = api.fill_picture(account.id, png, &current);
            // Five seconds total, not two 30-second request timeouts
            // holding up removal for a cosmetic change.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), picture).await;
        }
        Ok(self.shown())
    }

    /// Reads who owns the bot's app now. What a new owner wrote and Rho hasn't read yet counts as the owner's.
    pub(super) async fn read_app(&self, api: &Api) -> Result<(), Refused> {
        let app = api.application().await?;
        let (_, owner) = of_one_person(&app)?;
        self.change(|record, _| {
            let bot = record.bot.as_mut().ok_or(Refused::NoBot)?;
            let discord = bot.discord.as_mut();
            let discord = discord.filter(|discord| discord.application == app.id);
            discord.ok_or(Refused::NotOnDiscord)?.is_of(owner);
            Ok(())
        })
    }

    /// Asks Discord as the bot, with the token read from the credential
    /// store the first time.
    pub(super) async fn api(&self) -> Result<Arc<Api>, Refused> {
        self.readable()?;
        {
            let state = self.state();
            state.record.discord()?;
            if let Some(api) = &state.live.api {
                return Ok(Arc::clone(api));
            }
        }
        let credentials = Arc::clone(&self.0.credentials);
        let key = self.token_key();
        let token = read_off_workers(move || credentials.get_secret_fresh(&key))
            .await
            .and_then(|read| read)
            .map_err(|error| Refused::TokenNotRead(error.to_string()))?;
        let token = SecretValue::new(token.ok_or(Refused::BadToken)?);
        let api = Arc::new(self.discord_api(token)?);
        let live = &mut self.state().live;
        Ok(Arc::clone(live.api.get_or_insert(api)))
    }

    /// The channels the bot can see, by server and name.
    pub async fn channels(&self) -> Result<Vec<BotVisibleChannel>, Refused> {
        let api = self.api().await?;
        let mut visible = Vec::new();
        for server in api.servers().await? {
            let id = server.id;
            let name = cleaned(server.name.as_deref().unwrap_or_default());
            let server = BotServer::new(id.to_string(), name);
            for channel in api.channels(id).await? {
                let name = cleaned(channel.name.as_deref().unwrap_or_default());
                visible.push(BotVisibleChannel::new(
                    channel.id.to_string(),
                    name,
                    server.clone(),
                ));
            }
        }
        visible.sort_by(|left, right| {
            (&left.server.name, &left.name).cmp(&(&right.server.name, &right.name))
        });
        Ok(visible)
    }

    /// Adds `channel`. Only the @s written from now on count.
    pub async fn add_channel(&self, channel: ChannelId) -> Result<(), Refused> {
        let api = self.api().await?;
        let found = match api.channel(channel).await {
            Err(ApiError::NotShown) => return Err(Refused::NotAChannel),
            found => found?,
        };
        let server = found
            .guild_id
            .filter(|_| found.is_text())
            .ok_or(Refused::NotAChannel)?;
        let servers = api.servers().await?;
        let of = servers.into_iter().find(|on| on.id == server);
        let server_name = of.and_then(|on| on.name).ok_or(Refused::NotAChannel)?;
        let noticed = match api.newest(server, &found).await {
            Err(ApiError::NotShown) => return Err(Refused::NoHistory),
            noticed => noticed?,
        };
        let folder = self.folder(channel);
        self.change(|record, live| {
            record.refuse_while_removing(live)?;
            let discord = record.discord_mut()?;
            // Under the record's lock: made before, a removal could begin in
            // between and leave it behind.
            std::fs::create_dir_all(&folder)
                .map_err(|error| Refused::NotSaved(format!("{}: {error}", folder.display())))?;
            discord.channels.entry(channel).or_insert_with(|| {
                let server = Server {
                    id: server,
                    name: cleaned(&server_name),
                };
                let name = cleaned(found.name.as_deref().unwrap_or_default());
                Channel::new(name, server, noticed)
            });
            Ok(())
        })?;
        self.0.behind.notify_one();
        Ok(())
    }

    /// Who has a level in `channel`, then who else wrote there of late.
    pub async fn writers(&self, channel: ChannelId) -> Result<Vec<BotAccount>, Refused> {
        let api = self.api().await?;
        if !self
            .state()
            .record
            .discord()?
            .channels
            .contains_key(&channel)
        {
            return Err(Refused::NotAdded);
        }
        let messages = api.recent(channel).await?;
        let state = self.state();
        let discord = state.record.discord()?;
        let added = discord.channels.get(&channel).ok_or(Refused::NotAdded)?;
        // A webhook's posts carry any name, and no account.
        let others: BTreeMap<_, _> = messages
            .into_iter()
            .filter(|message| message.webhook_id.is_none() && message.author.id != discord.account)
            .filter(|message| discord.level(channel, message.author.id) == Level::None)
            .map(|message| (message.author.id, message.author))
            .collect();
        let mut others: Vec<_> = others
            .into_iter()
            .map(|(id, user)| {
                let account = Account {
                    name: cleaned(&user.username),
                    bot: user.bot,
                    level: Level::None,
                };
                shown_account(id, &account)
            })
            .collect();
        others.sort_by(|left, right| left.name.cmp(&right.name));
        let mut accounts = discord.accounts(added);
        accounts.append(&mut others);
        Ok(accounts)
    }

    /// Sets what `account` may do in `channel`: less at once, more from its
    /// next @.
    pub async fn set_level(
        &self,
        channel: ChannelId,
        account: AccountId,
        level: BotLevel,
    ) -> Result<(), Refused> {
        let level = match level {
            BotLevel::None => Level::None,
            BotLevel::Ask => Level::Ask,
            BotLevel::Work => Level::Work,
            _ => return Err(Refused::UnknownLevel),
        };
        let (now, known) = {
            let state = self.state();
            let discord = state.record.discord()?;
            let added = discord.channels.get(&channel).ok_or(Refused::NotAdded)?;
            if account == discord.owner.id {
                return Err(Refused::Owner);
            }
            let known = added.accounts.get(&account).cloned();
            (discord.level(channel, account), known)
        };
        let user = match known {
            Some(known) => Account { level, ..known },
            None if level == Level::None => return Ok(()),
            None => match self.api().await?.account(account).await {
                Err(ApiError::NotShown) => return Err(Refused::NoAccount),
                user => {
                    let user = user?;
                    Account {
                        name: cleaned(&user.username),
                        bot: user.bot,
                        level,
                    }
                }
            },
        };
        let _reading = if level > now {
            // What he wrote before now, and Rho hasn't read, keeps his old
            // level.
            let reading = self.0.reading.lock().await;
            let api = self.api().await?;
            let read = self.read_history(&api, channel, &reading).await;
            if read.is_err() {
                // The channel is behind now, whoever asked for it.
                self.0.behind.notify_one();
            }
            read?;
            Some(reading)
        } else {
            None
        };
        self.change(|record, _| {
            let discord = record.discord_mut()?;
            // Lowered while this waited, it stays so.
            if discord.level(channel, account) != now {
                return Err(Refused::LevelChanged);
            }
            let channel = discord
                .channels
                .get_mut(&channel)
                .ok_or(Refused::NotAdded)?;
            match level {
                Level::None => {
                    channel.accounts.remove(&account);
                    channel.owes_nobody(account);
                }
                Level::Ask | Level::Work => {
                    channel.accounts.insert(account, user);
                    if level < Level::Work {
                        channel.withdraw_work(account);
                    }
                }
            }
            Ok(())
        })
    }

    pub fn set_work_approval(
        &self,
        channel: ChannelId,
        revision: &str,
        required: bool,
    ) -> Result<(), Refused> {
        self.change(|record, _| {
            let channel = record
                .discord_mut()?
                .channels
                .get_mut(&channel)
                .ok_or(Refused::NotAdded)?;
            channel.work_approval.change(revision, required)?;
            channel.invalidate_requests();
            Ok(())
        })
    }

    /// Whether the owner confirms each post of the private chat to `channel`.
    pub fn set_post_approval(
        &self,
        channel: ChannelId,
        revision: &str,
        required: bool,
    ) -> Result<(), Refused> {
        self.change(|record, _| {
            let channels = &mut record.discord_mut()?.channels;
            let channel = channels.get_mut(&channel).ok_or(Refused::NotAdded)?;
            channel.post_approval.change(revision, required)
        })
    }

    /// The loosest mode new work from `channel` runs in. What was asked for
    /// keeps the mode its question named.
    pub fn set_default_mode(
        &self,
        channel: ChannelId,
        mode: rho_protocol::PermissionMode,
    ) -> Result<(), Refused> {
        let mode = PermissionMode::try_from(mode).ok();
        let mode = mode.and_then(DefaultMode::new);
        let mode = mode.ok_or(Refused::NotADefaultMode)?;
        self.change(|record, _| {
            let channels = &mut record.discord_mut()?.channels;
            let channel = channels.get_mut(&channel).ok_or(Refused::NotAdded)?;
            channel.default_mode = mode;
            Ok(())
        })
    }

    /// Lets the bot use the web in `channel`, or no longer.
    pub fn set_web_access(&self, channel: ChannelId, allowed: bool) -> Result<(), Refused> {
        self.change(|record, _| {
            let channels = &mut record.discord_mut()?.channels;
            let channel = channels.get_mut(&channel).ok_or(Refused::NotAdded)?;
            channel.web_access = allowed;
            Ok(())
        })
    }

    /// What [`Self::allow_shell_access`] takes, from before the check whether
    /// this machine can run commands.
    pub fn shell_link(&self, channel: ChannelId) -> Result<Arc<()>, Refused> {
        let state = self.state();
        let channel = state.record.discord()?.channels.get(&channel);
        Ok(channel.ok_or(Refused::NotAdded)?.shell_link.clone())
    }

    /// Lets the bot run commands in `channel`, unless that was taken away since
    /// `link` was read.
    pub fn allow_shell_access(&self, channel: ChannelId, link: &Arc<()>) -> Result<(), Refused> {
        self.change(|record, _| {
            let channels = &mut record.discord_mut()?.channels;
            let channel = channels.get_mut(&channel).ok_or(Refused::NotAdded)?;
            if !Arc::ptr_eq(&channel.shell_link, link) {
                return Err(Refused::ApprovalChanged);
            }
            channel.shell_access = true;
            Ok(())
        })
    }

    /// Lets the bot run no more commands in `channel`.
    pub fn take_shell_access(&self, channel: ChannelId) -> Result<(), Refused> {
        self.change(|record, _| {
            let channels = &mut record.discord_mut()?.channels;
            let channel = channels.get_mut(&channel).ok_or(Refused::NotAdded)?;
            channel.take_shell_access();
            Ok(())
        })
    }

    /// Lets the bot read the folder `path` for `channel`, or no longer.
    pub fn set_can_read(
        &self,
        channel: ChannelId,
        path: &Path,
        allowed: bool,
    ) -> Result<(), Refused> {
        let real = match allowed {
            true => Some(folders::readable(path, &self.0.rho_home).map_err(Refused::Folder)?),
            false => rho_other_agents::paths::canonicalize(path).ok(),
        };
        self.change(|record, _| {
            let discord = record.discord_mut()?;
            let added = discord
                .channels
                .get_mut(&channel)
                .ok_or(Refused::NotAdded)?;
            let can_read = &mut added.can_read;
            if allowed {
                can_read.extend(real);
                return Ok(());
            }
            // Listed as it was when added: one that is gone, or leads
            // elsewhere by now, comes off by that.
            let by_real = real.is_some_and(|real| can_read.remove(&real));
            match can_read.remove(path) || by_real {
                true => {
                    added.invalidate_projects();
                    Ok(())
                }
                false => Err(Refused::NotReadable),
            }
        })
    }
}

#[cfg(test)]
#[path = "work_approval_tests.rs"]
mod work_approval_tests;

#[cfg(test)]
#[path = "setup_tests.rs"]
mod tests;
