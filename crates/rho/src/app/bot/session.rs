//! What a channel's session may do, whatever its model was talked into: read
//! what the channel may, and answer there. Everything is asked of the record
//! anew each time, so a level or a folder taken away counts at once.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::DaemonId;
use rho_sdk::{SessionId, Workspace};
use rho_tools::{workspace_walk, FileLimit, SeenFiles};

use super::{
    chat::BotSession,
    discord::api::{Api, ApiError},
    folders,
    ids::{AccountId, ChannelId},
    memory,
    post::{Place, Post, LONGEST},
    prompts,
    record::{Ask, Channel, Level},
    reminder::Reminder,
    service::{Bots, Refused},
    shown::cleaned,
    work::LONGEST_TASK,
};
use crate::{
    app::pull_requests::PrId,
    paths::BotPlace,
    prompt::{HostPrompt, HostPromptMode},
    worktree::is_whole_project,
};

/// The most messages of one turn.
//
// The try's longest answers took three.
pub(crate) const POSTS: usize = 5;

/// How often a message or a reaction is sent when Discord can't be reached.
/// A message's nonce has Discord post it once, and a reaction is there once.
const TRIES: usize = 3;

/// A session that answers in a channel, as its tools and turns see it.
/// Clones share it.
#[derive(Clone)]
pub(crate) struct ChannelSession(Arc<Inner>);

struct Inner {
    bots: Bots,
    channel: ChannelId,
    session: SessionId,
    turn: Mutex<Turn>,
}

/// Who asked for a turn of a channel's session, which says whether it may
/// post. Whoever starts one says it, so a new kind of turn may not until
/// someone decides that.
#[derive(Clone, Debug, Default)]
pub(crate) enum Asker {
    /// Whoever wrote the @ it answers.
    At(Ask),
    /// Whoever had a pull request watched, of whose news it tells them.
    Watcher(Ask),
    /// The owner, who typed in Rho.
    Owner,
    /// Rho itself, or anyone else: it may read but not post.
    #[default]
    Other,
}

impl Asker {
    fn ask(&self) -> Option<&Ask> {
        match self {
            Self::At(ask) | Self::Watcher(ask) => Some(ask),
            Self::Owner | Self::Other => None,
        }
    }
}

/// A channel can name a project, but never a session.
pub(crate) enum WorkTarget {
    Project(String),
    Lead,
}

/// The turn under way, or the last one.
#[derive(Default)]
struct Turn {
    asker: Asker,
    posts: usize,
    /// The bots it @ed.
    called: BTreeSet<AccountId>,
    /// It reacted to its @.
    reacted: bool,
    /// Its reaction is all it meant to say: no message failed after it.
    reaction_answers: bool,
    /// It has its owner asked for work.
    wants_work: bool,
    /// The linked machines that let a call of it wait in vain. It asks them
    /// no more, so that one that is off holds an answer up once.
    silent: BTreeSet<DaemonId>,
    reminder: Reminder,
}

/// An account the bot may @.
struct Someone {
    name: String,
    bot: bool,
}

impl Bots {
    /// `session` as the bot's in `place`.
    pub(crate) fn session_in(&self, place: BotPlace, session: &SessionId) -> BotSession {
        match place {
            BotPlace::Chat => BotSession::Chat(self.chat_session(session)),
            BotPlace::Channel(channel) => {
                BotSession::Channel(self.channel_session(ChannelId(channel), session))
            }
        }
    }

    /// What `session` may do as `channel`'s.
    pub(super) fn channel_session(
        &self,
        channel: ChannelId,
        session: &SessionId,
    ) -> ChannelSession {
        ChannelSession(Arc::new(Inner {
            bots: self.clone(),
            channel,
            session: session.clone(),
            turn: Mutex::default(),
        }))
    }

    /// The folders added for `channel`, whatever became of them.
    fn shared_with(&self, channel: ChannelId) -> BTreeSet<PathBuf> {
        let state = self.state();
        let discord = state.record.discord().ok();
        discord
            .and_then(|discord| Some(discord.channels.get(&channel)?.can_read.clone()))
            .unwrap_or_default()
    }

    /// The folders `channel` may read now, its own first.
    fn folders(&self, channel: ChannelId) -> Vec<PathBuf> {
        let own = self.folder(channel);
        let own_is_real = crate::paths::canonicalize(&own).is_ok_and(|real| real == own);
        // One that is gone, or leads elsewhere by now, is not what a person
        // allowed.
        let still = |folder: &PathBuf| {
            folders::readable(folder, &self.0.rho_home).is_ok_and(|real| real == *folder)
        };
        let can_read = self.shared_with(channel).into_iter().filter(still);
        own_is_real
            .then_some(own)
            .into_iter()
            .chain(can_read)
            .collect()
    }
}

/// `path` written as the tools resolve one, which on Windows is not how
/// Rho's own paths are; `None` if it is gone or a symlink is on the way, which
/// could lead anywhere.
pub(super) fn as_resolved(path: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(path).ok()?;
    crate::paths::same(&resolved, path).then_some(resolved)
}

/// Whether a channel that may read `folder` sees `path`, which is resolved:
/// files and folders, as opening a pipe can wait for good.
pub(super) fn shares(folder: &Path, path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|found| found.is_file() || found.is_dir())
        && as_resolved(folder).is_some_and(|folder| workspace_walk::lists(&folder, path))
}

/// When `path` last changed, as a channel is told below what it reads.
pub(super) fn changed(path: &Path) -> Option<String> {
    let changed = std::fs::metadata(path).ok()?.modified().ok()?;
    let changed = chrono::DateTime::<chrono::Local>::from(changed);
    Some(format!(
        "(Last changed {}.)",
        changed.format("%Y-%m-%d %H:%M")
    ))
}

impl FileLimit for ChannelSession {
    fn allows(&self, path: &Path) -> bool {
        // Its memory also where Git ignores it, as it can write that.
        let folders = self.0.bots.folders(self.0.channel);
        self.is_current()
            && (self.is_memory(path) || folders.iter().any(|folder| shares(folder, path)))
    }

    fn allows_write(&self, path: &Path) -> bool {
        let asker = self.turn().asker.clone();
        self.is_memory(path) && self.may_post(&asker).is_ok()
    }

    fn note(&self, path: &Path) -> Option<String> {
        changed(path)
    }
}

impl ChannelSession {
    fn turn(&self) -> MutexGuard<'_, Turn> {
        // Its fields are only ever replaced or added to whole.
        self.0.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `path`, with every link followed, is the bot's `MEMORY.md`,
    /// there or not: in its very folder, and no other file too.
    fn is_memory(&self, path: &Path) -> bool {
        let own = self.0.bots.chat_folder();
        let is_own = as_resolved(&own).is_some_and(|own| path == own.join(memory::FILE));
        is_own && memory::is_alone(path)
    }

    pub(super) fn bots(&self) -> &Bots {
        &self.0.bots
    }

    pub(super) fn channel_id(&self) -> ChannelId {
        self.0.channel
    }

    /// Whether `machine` left a call of this turn without an answer.
    pub(super) fn is_silent(&self, machine: &DaemonId) -> bool {
        self.turn().silent.contains(machine)
    }

    pub(super) fn went_silent(&self, machine: &DaemonId) {
        self.turn().silent.insert(machine.clone());
    }

    /// Where its tools look for a path, relative ones from `root`: anywhere,
    /// as the limit says what is read and written, but on a network share only
    /// in a folder the channel may read and in the one of the bot's memory,
    /// whatever the session's mode.
    pub(crate) fn workspace(&self, root: &Path) -> Option<Workspace> {
        let workspace = Workspace::new(root).ok()?;
        let workspace = workspace
            .with_unrestricted_file_access()
            .without_network_paths();
        let Inner { bots, channel, .. } = &*self.0;
        let folders = bots.folders(*channel).into_iter();
        let folders = folders.chain([bots.chat_folder()]);
        Some(folders.fold(workspace, |workspace, folder| {
            workspace
                .clone()
                .with_granted_root(folder)
                .unwrap_or(workspace)
        }))
    }

    /// Whether what waits in its channel came before a message sent at
    /// `sent_ms`, whose turn then waits for that.
    pub(crate) fn goes_before(&self, sent_ms: u64) -> bool {
        let since = self.0.bots.waits_since(self.0.channel);
        since.is_some_and(|since| since <= sent_ms) && self.is_current()
    }

    /// The folders its channel may read that are a Git project each, whose
    /// pull requests it may read too. A part of a project isn't one: its pull
    /// requests tell of the rest.
    pub(crate) async fn projects(&self) -> Vec<PathBuf> {
        if !self.is_current() {
            return Vec::new();
        }
        let Inner { bots, channel, .. } = &*self.0;
        let (bots, channel) = (bots.clone(), *channel);
        // One on a dead share holds this up.
        let folders = tokio::task::spawn_blocking(move || bots.folders(channel)).await;
        let mut projects = Vec::new();
        for folder in folders.unwrap_or_default() {
            if is_whole_project(&folder).await {
                projects.push(folder);
            }
        }
        projects
    }

    /// Whose turn it is, to be told of a pull request it watches from now on.
    pub(crate) fn watcher(&self) -> Result<Ask, String> {
        let asker = self.turn().asker.clone();
        let ask = asker.ask().cloned();
        ask.ok_or("Only someone who @s you in the channel can have you watch one.".to_owned())
    }

    /// News of `pr` is told to `watcher` from now on.
    pub(crate) fn watch(&self, watcher: &Ask, pr: PrId) -> Result<(), String> {
        let watched = self.0.bots.watch(self.0.channel, watcher, pr);
        watched.map_err(|why| why.to_string())
    }

    /// News of `pr` is told to nobody here any more.
    pub(crate) fn unwatch(&self, pr: &PrId) {
        self.0.bots.unwatch(self.0.channel, pr);
    }

    /// Whether it is the one that answers in its channel, which another may
    /// be by now.
    pub(crate) fn is_current(&self) -> bool {
        let state = self.0.bots.state();
        let discord = state.record.discord().ok();
        discord
            .and_then(|discord| discord.channels.get(&self.0.channel)?.talk.as_ref())
            .is_some_and(|talk| talk.session == self.0.session.as_str())
    }

    /// Its bot's Rho chat, as it is now, which it may look up while it is the
    /// one that answers in its channel.
    pub(crate) fn rho_chat(&self) -> Option<String> {
        self.is_current().then(|| self.0.bots.chat().ok())??
    }

    /// A turn that `asker` asked for begins.
    pub(crate) fn turn_began(&self, asker: Asker) {
        *self.turn() = Turn {
            asker,
            ..Turn::default()
        };
    }

    pub(crate) fn owner_activity(&self) -> Option<rho_sdk::model::Message> {
        let ask = super::continuity::identity(self.turn().asker.ask()?);
        self.0
            .bots
            .channel_request(self.0.channel, &self.0.session, &ask)
    }

    /// What reminds the model, once in a turn that is about to end, that a
    /// person has no answer yet.
    pub(crate) fn reminder(&self) -> Option<String> {
        let mut turn = self.turn();
        let ask = turn.asker.ask()?.clone();
        let owed = {
            let state = self.0.bots.state();
            let discord = state.record.discord().ok()?;
            let answering = discord.channels.get(&self.0.channel)?.answering.as_ref()?;
            answering.owed && answering.ask == ask
        };
        let due = owed
            && !turn.reaction_answers
            && turn
                .reminder
                .due(&self.0.bots.0.reminded.channels, "channel");
        due.then(|| {
            "[Rho] The person who @ed you has no answer yet, and nobody in the channel sees what you write here. Answer with message_channel, or react if no words are needed.".to_owned()
        })
    }

    /// Whether the turn sent something, or has its owner asked for work.
    pub(super) fn may_end(&self) -> bool {
        let turn = self.turn();
        turn.posts > 0 || turn.reacted || turn.wants_work
    }

    /// The turn under way ends as its model meant it to, so its reaction was
    /// the answer. One that ends otherwise owes words.
    pub(crate) fn finished(&self) {
        let turn = self.turn();
        let ask = turn.asker.ask().filter(|_| turn.reaction_answers).cloned();
        drop(turn);
        if let Some(ask) = ask {
            self.0.bots.answered(self.0.channel, &ask);
        }
    }

    /// What its turns are told of the channel, as it is now: nothing once it is
    /// gone, when the session can do nothing either.
    pub(crate) fn host_prompt(&self, seen: &SeenFiles) -> HostPrompt {
        let Inner { bots, channel, .. } = &*self.0;
        // Both read files, so before the lock.
        let here = bots.folders(*channel).into_iter();
        let here = here.map(|folder| folder.display().to_string());
        let there = bots.folders_there(*channel).into_iter();
        let folders: Vec<_> = here.chain(there.map(|folder| folder.named())).collect();
        let memory = memory::read(&bots.chat_folder(), seen);
        let may_start = {
            let turn = self.turn();
            turn.asker.ask().is_some_and(|ask| ask.level == Level::Work)
        };
        let state = bots.state();
        let place = state.record.name().and_then(|name| {
            let discord = state.record.discord()?;
            Ok((name, discord, discord.channels.get(channel)))
        });
        let text = match place {
            Ok((name, discord, Some(channel))) => {
                prompts::channel(name, discord, channel, &folders, &memory, may_start)
            }
            _ => String::new(),
        };
        HostPrompt {
            mode: HostPromptMode::Append,
            text,
        }
    }

    /// Posts `text`, @ing the accounts `mention` names, where the turn's @
    /// was written. Says what came of it, for the model.
    pub(crate) async fn post(&self, text: &str, mention: &[String]) -> Result<String, String> {
        let posted = self.try_post(text, mention).await;
        if posted.is_err() {
            self.turn().reaction_answers = false;
        }
        posted
    }

    async fn try_post(&self, text: &str, mention: &[String]) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("There is no text to post.".to_owned());
        }
        let Inner { bots, channel, .. } = &*self.0;
        let asker = self.turn().asker.clone();
        self.may_post(&asker)?;
        let ask = asker.ask();
        let api = bots.api().await.map_err(not_sent)?;
        let place = ask.and_then(|ask| ask.thread).unwrap_or(*channel);
        let mut addressed = text.to_owned();
        let called = match mention {
            [] => BTreeMap::new(),
            mention => self.named(&api, place, mention, &mut addressed).await?,
        };
        let bots_called: Vec<_> = called
            .iter()
            .filter(|(_, someone)| someone.bot)
            .map(|(id, _)| *id)
            .collect();
        let first = {
            let mut turn = self.turn();
            if turn.posts >= POSTS {
                return Err(format!("Limit reached: {POSTS} messages in one turn."));
            }
            if bots_called.iter().any(|bot| turn.called.contains(bot)) {
                return Err("This turn already @ed that bot. It can do so once.".to_owned());
            }
            turn.posts += 1;
            turn.called.extend(&bots_called);
            turn.posts == 1
        };
        let mut post = Post::new(
            &addressed,
            called.into_keys().collect(),
            format!("{:024x}", rand::random::<u128>() >> 32),
        );
        post.whole = post.whole.map(|_| text.to_owned());
        let place = Place {
            channel: place,
            reply_to: ask.filter(|_| first).map(|ask| ask.message),
        };
        let sent = self
            .tried(&asker, || bots.post(&api, *channel, place, &post))
            .await;
        let mut turn = self.turn();
        if let Err(why) = sent {
            turn.posts -= 1;
            turn.called.retain(|bot| !bots_called.contains(bot));
            return Err(why);
        }
        let left = POSTS - turn.posts;
        drop(turn);
        if let Some(ask) = ask {
            bots.delivered(*channel, &self.0.session, ask, &post.text);
            bots.answered(*channel, ask);
        }
        let whole = match post.whole {
            Some(_) => ", its beginning with the whole in a file",
            None => "",
        };
        Ok(format!("Posted{whole}. This turn can post {left} more."))
    }

    /// Proposes exactly one task to the owner for the current @.
    pub(crate) async fn start_work(
        &self,
        target: WorkTarget,
        task: &str,
    ) -> Result<String, String> {
        let task = task.trim();
        match task.chars().count() {
            0 => return Err("The task is empty.".to_owned()),
            1..=LONGEST_TASK => {}
            chars => {
                return Err(format!(
                    "A task can have {LONGEST_TASK} characters; this one has {chars}."
                ))
            }
        }
        let asker = self.turn().asker.clone();
        self.may_post(&asker)?;
        let Inner { bots, channel, .. } = &*self.0;
        let ask = asker.ask().ok_or("Nobody asked for work in this turn.")?;
        let folder = match target {
            WorkTarget::Lead => {
                let required = bots
                    .propose(*channel, ask, /*project*/ None, task)
                    .map_err(not_asked_for)?;
                self.turn().wants_work = true;
                if !required {
                    return Ok("Message requested. Rho posts whether it was delivered, and you are told if the lead replies.".to_owned());
                }
                return Ok("Your owner will be asked in your Rho chat when this turn ends. Say only that approval is pending. Rho posts whether it was delivered, and you are told if the lead replies.".to_owned());
            }
            WorkTarget::Project(folder) => folder,
        };
        let required = bots
            .want_work(*channel, ask, folder.trim(), task)
            .await
            .map_err(not_asked_for)?;
        self.turn().wants_work = true;
        if !required {
            return Ok("Requested work. Tell the channel it is pending.".to_owned());
        }
        Ok("Your owner is asked once this turn ends. Say here that you're asking them; Rho posts their answer.".to_owned())
    }

    /// The work it had started whose end it wasn't told yet, for the model.
    pub(crate) fn open_work(&self) -> Result<String, String> {
        if !self.is_current() {
            return Err("This session no longer answers in the channel.".to_owned());
        }
        let Inner { bots, channel, .. } = &*self.0;
        bots.open_work(*channel).map_err(why_not)
    }

    /// Has the work of `session` stopped, for the @ it answers.
    pub(crate) fn stop_work(&self, session: &str) -> Result<String, String> {
        let asker = self.turn().asker.clone();
        self.may_post(&asker)?;
        let ask = asker.ask().ok_or("Nobody asked for this in this turn.")?;
        let Inner { bots, channel, .. } = &*self.0;
        let stopped = bots.stop_work(*channel, ask, session.trim());
        stopped.map_err(|why| format!("Not stopped: {}.", why_not(why)))?;
        Ok("It is being stopped, and you are told once it has. If it had started workflows or other sessions, those go on: say so, and don't say that everything stopped.".to_owned())
    }

    /// Reacts with `emoji` to the message that @ed the bot, once in a turn.
    /// Says what came of it, for the model.
    pub(crate) async fn react(&self, emoji: &str) -> Result<String, String> {
        let emoji = emoji.trim();
        // A server's own is `name:id`, and each standard one has more than
        // ASCII in it.
        if emoji.is_ascii() || emoji.contains(':') {
            return Err("That is no standard emoji. Give one as it is, such as 👍.".to_owned());
        }
        let asker = self.turn().asker.clone();
        self.may_post(&asker)?;
        let ask = asker.ask().ok_or("No message @ed you in this turn.")?;
        let api = self.0.bots.api().await.map_err(not_sent)?;
        if std::mem::replace(&mut self.turn().reacted, true) {
            return Err("Limit reached: 1 reaction in one turn.".to_owned());
        }
        let place = ask.thread.unwrap_or(self.0.channel);
        let sent = self.tried(&asker, || api.react(place, ask.message, emoji));
        if let Err(why) = sent.await {
            self.turn().reacted = false;
            return Err(format!("{why} Answer with message_channel."));
        }
        self.turn().reaction_answers = true;
        Ok("Reacted.".to_owned())
    }

    /// Runs `send`, up to [`TRIES`] times while Discord can't be reached,
    /// checking before each that `asker` may still have an answer.
    async fn tried<Sent: Future<Output = Result<(), ApiError>>>(
        &self,
        asker: &Asker,
        send: impl Fn() -> Sent,
    ) -> Result<(), String> {
        let mut sent = Ok(());
        for _ in 0..TRIES {
            // As late as can be: he may have lost his level meanwhile.
            self.may_post(asker)?;
            sent = send().await;
            if !matches!(sent, Err(ApiError::Unreachable(_))) {
                break;
            }
        }
        sent.map_err(not_sent)
    }

    /// Whether the turn under way may use the web: only here is that decided,
    /// for what its model is offered and for each call.
    pub(crate) fn may_browse(&self) -> bool {
        self.may(|channel| channel.web_access)
    }

    /// Whether the turn under way may run commands.
    pub(crate) fn may_run_commands(&self) -> bool {
        self.may(|channel| channel.shell_access)
    }

    /// Whether the channel's settings allow the turn under way what `allowed`
    /// reads of them, and who it answers may still ask.
    fn may(&self, allowed: impl FnOnce(&Channel) -> bool) -> bool {
        let asker = self.turn().asker.clone();
        let is_allowed = {
            let state = self.0.bots.state();
            let discord = state.record.discord().ok();
            discord
                .and_then(|discord| discord.channels.get(&self.0.channel))
                .is_some_and(allowed)
        };
        is_allowed && self.may_post(&asker).is_ok()
    }

    /// The folders added for the channel whose projects a command gets now. It
    /// looks them up on the disk.
    pub(crate) fn command_folders(&self) -> Vec<PathBuf> {
        let Inner { bots, channel, .. } = &*self.0;
        let mut folders = bots.folders(*channel);
        // The disk can take a while, and one may be taken back meanwhile.
        let shared = bots.shared_with(*channel);
        folders.retain(|folder| shared.contains(folder));
        folders
    }

    fn may_post(&self, asker: &Asker) -> Result<(), String> {
        if !self.is_current() {
            return Err("This session no longer answers in the channel.".to_owned());
        }
        match asker {
            Asker::At(ask) if !self.0.bots.may_still_ask(self.0.channel, ask) => {
                Err("The account that asked may not ask any more.".to_owned())
            }
            Asker::At(_) | Asker::Watcher(_) | Asker::Owner => Ok(()),
            Asker::Other => Err("Nobody asked for this in the channel.".to_owned()),
        }
    }

    /// The accounts `mention` names, by id or name: those with a level here,
    /// and whoever wrote in `place` of late.
    async fn named(
        &self,
        api: &Api,
        place: ChannelId,
        mention: &[String],
        text: &mut String,
    ) -> Result<BTreeMap<AccountId, Someone>, String> {
        let writers = api.messages(place, /*before*/ None).await;
        let writers = writers.map_err(not_sent)?;
        let known: BTreeMap<AccountId, Someone> = {
            let state = self.0.bots.state();
            let discord = state.record.discord();
            let discord = discord.map_err(|_| "The bot was removed.")?;
            let channel = discord.channels.get(&self.0.channel);
            let channel = channel.ok_or("The channel was removed.")?;
            let writers = writers
                .into_iter()
                .filter(|message| message.webhook_id.is_none())
                .map(|message| {
                    (
                        message.author.id,
                        cleaned(&message.author.username),
                        message.author.bot,
                    )
                });
            let accounts = channel.accounts.iter();
            let accounts = accounts.map(|(id, account)| (*id, account.name.clone(), account.bot));
            let owner = (discord.owner.id, discord.owner.name.clone(), false);
            writers
                .chain(accounts)
                .chain([owner])
                .filter(|(id, ..)| *id != discord.account)
                .map(|(id, name, bot)| (id, Someone { name, bot }))
                .collect()
        };
        let mut named = BTreeSet::new();
        let mut placements = Vec::new();
        for asked in mention {
            let name = asked
                .trim()
                .trim_start_matches(['<', '@', '!'])
                .trim_end_matches('>');
            let by_id = name.parse().ok().filter(|id| known.contains_key(id));
            let by_name = || {
                let same = |someone: &Someone| someone.name.eq_ignore_ascii_case(name);
                known.iter().filter(move |(_, someone)| same(someone))
            };
            let id = match (by_id, by_name().count()) {
                (Some(id), _) => id,
                (None, 1) => by_name().map(|(id, _)| *id).next().expect("there is one"),
                (None, 0) => return Err(format!("No account here is called {asked:?}.")),
                (None, _) => {
                    let ids: Vec<_> = by_name().map(|(id, _)| id.to_string()).collect();
                    let ids = ids.join(", ");
                    return Err(format!(
                        "Several accounts are called {asked:?}. Name one by its id: {ids}."
                    ));
                }
            };
            placements.push((name, id));
            named.insert(id);
        }
        // They would leave little of a long text.
        if named
            .iter()
            .map(|id| super::post::name(*id).len())
            .sum::<usize>()
            > LONGEST / 2
        {
            return Err("Those are too many accounts for one message.".to_owned());
        }
        *text = super::post::place_names(text, placements);
        Ok(known
            .into_iter()
            .filter(|(id, _)| named.contains(id))
            .collect())
    }
}

/// What the model, and a person who reads along, is told of `error`.
fn not_sent(error: impl std::fmt::Display) -> String {
    format!("Not sent: {error}.")
}

/// Why nothing was asked for, for the channel's model, which may post it: only
/// what is worded for a channel. The log has the rest, which can name a path
/// of this machine.
fn not_asked_for(why: Refused) -> String {
    format!("Not asked for: {}.", why_not(why))
}

/// Why nothing came of what a channel's turn wants of work, for its model.
fn why_not(why: Refused) -> String {
    match why {
        Refused::MayNotStart
        | Refused::NoLead
        | Refused::NotDirect
        | Refused::NoOpenWork
        | Refused::OnLinkedMachine
        | Refused::AlreadyRequested
        | Refused::TooManyOpen
        | Refused::NotAdded
        | Refused::Folder(_) => why.to_string(),
        Refused::ApprovalChanged => {
            "the owner's approval setting for work here changed meanwhile; it takes a new message"
                .to_owned()
        }
        Refused::NoBot
        | Refused::ChooseBot
        | Refused::Creating
        | Refused::UnknownBot
        | Refused::ApplicationInUse
        | Refused::NoName
        | Refused::LongName(_)
        | Refused::UnknownFace
        | Refused::NotOnDiscord
        | Refused::NotAToken
        | Refused::BadToken
        | Refused::Team
        | Refused::AnotherBot(_)
        | Refused::NotConnected
        | Refused::Id(_)
        | Refused::NotAChannel
        | Refused::NoHistory
        | Refused::Owner
        | Refused::NoAccount
        | Refused::NotADefaultMode
        | Refused::LevelChanged
        | Refused::OtherWork
        | Refused::HadStopped
        | Refused::NotAsked
        | Refused::Deciding
        | Refused::NotReadable
        | Refused::UnknownLevel
        | Refused::UnknownPart
        | Refused::Removing(_)
        | Refused::NotRemoved(_)
        | Refused::FolderAway(_)
        | Refused::Discord(_)
        | Refused::TokenNotRead(_)
        | Refused::NotSaved(_)
        | Refused::Unreadable(_) => {
            tracing::warn!(%why, "could not do what a channel wants of work");
            "Rho could not do that now, and its log says why".to_owned()
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "projects_tests.rs"]
mod projects_tests;
