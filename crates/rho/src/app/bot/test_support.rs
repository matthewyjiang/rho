//! A Discord on loopback for the bot's tests: its HTTP API. What the live
//! connection brings is given to the bot by the tests themselves.

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use rho_protocol::{DaemonId, DaemonIdentity, SecretValue};
use rho_providers::credentials::{CredentialStore as _, MemoryCredentialStore};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
};

use super::{
    approvals::{There, Work},
    discord::{gateway::Event, wire::Guild, Hosts},
    ids::{AccountId, ChannelId, MessageId},
    record::{Ask, Level},
    removal::Part,
    service::Bots,
    setup::TOKEN as ACCOUNT,
};
use crate::permission::PermissionMode;

pub(super) const TOKEN: &str = "fake-token";
pub(in crate::app) const CHANNEL: ChannelId = ChannelId(100);
pub(super) const OTHER: ChannelId = ChannelId(101);
pub(in crate::app) const OWNER: AccountId = AccountId(1);
pub(super) const BOT: AccountId = AccountId(2);
pub(in crate::app) const JOHN: AccountId = AccountId(3);
/// Another bot.
pub(super) const ROBOT: AccountId = AccountId(8);
const SERVER: &str = "50";
/// How long a wake that is due may take, on however busy a machine.
pub(in crate::app) const TRIPWIRE: Duration = Duration::from_secs(30);

/// What the fake answers with; tests change it as people would.
pub(super) struct World {
    pub(super) rate_limit_posts: bool,
    pub(super) lose_receipt: bool,
    pub(super) member: Value,
    pub(super) app: Value,
    pub(super) profile: Value,
    pub(super) stall_profile: Option<tokio::sync::oneshot::Sender<()>>,
    pub(super) profile_changes: Vec<Value>,
    pub(super) messages: HashMap<ChannelId, Vec<Value>>,
    pub(super) open: Vec<Value>,
    /// The last archived first.
    pub(super) archived: Vec<Value>,
    pub(super) asked: Vec<String>,
    /// The files people attached, by path, and which were downloaded.
    pub(super) files: HashMap<String, Vec<u8>>,
    pub(super) downloaded: Vec<String>,
    /// What the bot posted, and where, the oldest first.
    pub(super) posted: Vec<(ChannelId, Value)>,
    pub(super) file: Option<String>,
    /// The reactions of the bot, each with where, on what and as it came.
    pub(super) reactions: Vec<String>,
    /// Refuses what the bot writes, with this code of Discord's.
    pub(super) refuses: Option<u64>,
    /// Lets the bot read what is written as it comes, but no history.
    pub(super) no_history: bool,
    /// Answers nothing but this error.
    pub(super) down: Option<u16>,
    /// Happens as messages are next asked for.
    pub(super) meanwhile: Option<Box<dyn FnOnce() + Send>>,
}

pub(crate) struct Fake {
    address: SocketAddr,
    world: Arc<Mutex<World>>,
    pub(super) credentials: Arc<MemoryCredentialStore>,
    home: PathBuf,
    /// Holds `home`, if the fake made it.
    _folder: Option<tempfile::TempDir>,
}

pub(super) fn app(id: &str) -> Value {
    json!({
        "id": id, "flags": 0,
        "bot": { "id": BOT, "username": "matt-rho", "bot": true },
        "owner": { "id": OWNER, "username": "matt" },
    })
}

/// A public thread of [`CHANNEL`], whose last message is `last`.
pub(super) fn thread(id: u64, last: u64, archived_at: &str) -> Value {
    json!({
        "id": id.to_string(), "type": 11, "name": "thread", "parent_id": CHANNEL,
        "last_message_id": last.to_string(),
        "thread_metadata": { "archive_timestamp": archived_at },
    })
}

/// A session that answers one who may start work in a channel with none.
pub(crate) async fn channel_session() -> (Fake, super::ChannelSession) {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let work = rho_protocol::BotLevel::Work;
    bots.set_level(CHANNEL, JOHN, work).await.unwrap();
    let session = fake.answering(&bots, 201);
    (fake, session)
}

/// A session that answers John in a channel of a bot whose Rho chat is `chat`.
pub(crate) async fn channel_session_with_chat(
    chat: &rho_sdk::SessionId,
) -> (Fake, Bots, super::ChannelSession) {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    bots.set_chat(chat).unwrap();
    let session = fake.answering(&bots, 201);
    (fake, bots, session)
}

impl Fake {
    pub(in crate::app) async fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let fake = Self::start_in(folder.path().to_path_buf()).await;
        Self {
            _folder: Some(folder),
            ..fake
        }
    }

    /// One whose bot is kept in the Rho home `home`.
    pub(in crate::app) async fn start_in(home: PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let world = Arc::new(Mutex::new(World {
            app: app("9"),
            profile: json!({ "id": BOT, "bot": true, "avatar": null }),
            profile_changes: Vec::new(),
            stall_profile: None,
            rate_limit_posts: false,
            lose_receipt: false,
            member: json!({ "id": JOHN, "username": name_of(JOHN) }),
            messages: HashMap::new(),
            open: Vec::new(),
            archived: Vec::new(),
            asked: Vec::new(),
            files: HashMap::new(),
            downloaded: Vec::new(),
            posted: Vec::new(),
            file: None,
            reactions: Vec::new(),
            refuses: None,
            no_history: false,
            down: None,
            meanwhile: None,
        }));
        let served = Arc::clone(&world);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(stream, Arc::clone(&served)));
            }
        });
        let fake = Self {
            address,
            world,
            credentials: Arc::default(),
            home,
            _folder: None,
        };
        std::fs::create_dir_all(fake.state_dir()).unwrap();
        fake
    }

    pub(in crate::app) fn home(&self) -> &Path {
        &self.home
    }

    pub(super) fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    fn state_dir(&self) -> PathBuf {
        crate::daemon::state_dir(&self.home)
    }

    pub(super) fn file(&self) -> PathBuf {
        self.state_dir().join("bot.json")
    }

    /// The daemon's bot, as one that starts finds it.
    pub(in crate::app) fn bots(&self) -> Bots {
        Bots::at(
            Hosts::fake(self.address),
            &self.state_dir(),
            &self.home,
            Arc::clone(&self.credentials) as _,
            Box::new(|_| None),
        )
    }

    /// A bot in [`CHANNEL`], where John can ask, connected and read so far.
    pub(in crate::app) async fn in_channel(&self) -> Bots {
        let bots = self.bots();
        bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
        self.connect(&bots);
        bots.add_channel(CHANNEL).await.unwrap();
        self.read(&bots).await;
        let ask = rho_protocol::BotLevel::Ask;
        bots.set_level(CHANNEL, JOHN, ask).await.unwrap();
        self.world().asked.clear();
        bots
    }

    /// Another Discord application, with the very same channel and writer.
    pub(in crate::app) async fn another_in_channel(&self, bots: &Bots) {
        bots.add_discord(&SecretValue::new("second-token"))
            .await
            .unwrap();
        self.connect(bots);
        bots.add_channel(CHANNEL).await.unwrap();
        self.read(bots).await;
    }

    /// Whether a token is saved.
    pub(in crate::app) fn has_token(&self) -> bool {
        self.credentials.get_secret(ACCOUNT).unwrap().is_some()
    }

    /// Removes `part`, as if all of it were deleted.
    pub(super) async fn remove(&self, bots: &Bots, part: Part) {
        bots.begin_removal(part).await.unwrap();
        bots.end_removal(Ok(())).unwrap();
    }

    /// Asks the person for work that John wants in the channel.
    pub(in crate::app) fn asks_for_work(&self, bots: &Bots, task: &str) {
        self.asks_for_work_in(bots, Path::new("/code/shop"), task);
    }

    pub(in crate::app) fn asks_for_work_in(&self, bots: &Bots, folder: &Path, task: &str) {
        self.asks_for_work_on(bots, /*machine*/ None, folder, task);
    }

    /// As [`Self::asks_for_work_in`], on a linked machine if one is given.
    pub(in crate::app) fn asks_for_work_on(
        &self,
        bots: &Bots,
        machine: Option<DaemonIdentity>,
        folder: &Path,
        task: &str,
    ) {
        let me = bots.state().record.discord().unwrap().account;
        let text = format!("<@{me}> look");
        let work = Work {
            approved: false,
            folder: folder.to_path_buf(),
            there: machine.map(|machine| There {
                machine,
                shown: folder.display().to_string(),
            }),
            task: task.to_owned(),
            mode: PermissionMode::Supervised,
        };
        let ask = ask(201, /*thread*/ None, JOHN, Level::Work);
        bots.change_channel(CHANNEL, |channel| channel.fixture_request(ask, work, text));
    }

    /// Begins a new session, as after one that could not be resumed.
    pub(super) fn connect(&self, bots: &Bots) {
        bots.hear(Event::Ready);
        bots.hear(self.server());
    }

    /// The event that tells of the server.
    pub(super) fn server(&self) -> Event {
        let server = json!({ "id": SERVER, "name": "Lunar", "threads": self.world().open });
        Event::Server(serde_json::from_value::<Guild>(server).unwrap())
    }

    /// Reads what no connection brought.
    pub(super) async fn read(&self, bots: &Bots) {
        let api = bots.api().await.unwrap();
        bots.catch_up(&api).await.unwrap();
    }

    /// `who` @s the bot in `place`, which the history has from now on.
    /// Returns the event that brings it.
    pub(super) fn at(&self, id: u64, who: AccountId, place: ChannelId) -> Event {
        self.wrote(id, who, place, &format!("<@{BOT}> look"))
    }

    pub(in crate::app) fn asks_by(&self, bots: &Bots, who: AccountId, id: u64) {
        bots.hear(self.at(id, who, CHANNEL));
    }

    pub(in crate::app) fn asks_with_picture(&self, bots: &Bots, id: u64) {
        bots.hear(self.with_picture(self.at(id, JOHN, CHANNEL), "/attachments/1"));
    }

    pub(in crate::app) fn later_message(&self) -> u64 {
        let now = chrono::Utc::now().timestamp_millis();
        u64::try_from(now + 1000 - MessageId(0).at_ms()).unwrap() << 22
    }

    pub(in crate::app) async fn owner_exchange(&self, bots: &Bots, id: &rho_sdk::SessionId) {
        bots.set_session(CHANNEL, id.as_str()).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let message = u64::try_from(now - MessageId(0).at_ms()).unwrap() << 22;
        bots.hear(self.wrote(
            message,
            OWNER,
            CHANNEL,
            &format!("<@{BOT}> Which should I try, the ferry or the train?"),
        ));
        let ask = bots.next_ask(CHANNEL).unwrap().unwrap();
        bots.read_ask(CHANNEL, &ask).await.unwrap().unwrap();
        assert!(bots.take_ask(CHANNEL, &ask, id.as_str()).unwrap());
        let session = bots.channel_session(CHANNEL, id);
        session.turn_began(super::Asker::At(ask));
        session
            .post(
                "First: the ferry is scenic. Second: the train takes 45 minutes.",
                &[],
            )
            .await
            .unwrap();
    }

    /// A live human mention answered through the real channel tool with a
    /// scripted provider, not by constructing a pending approval.
    pub(in crate::app) async fn propose(&self, bots: &Bots, id: u64, task: &str) {
        self.work_request(
            bots,
            JOHN,
            id,
            "Please ask our lead to check the shipment.",
            json!({"target":"lead","task":task}),
            super::Modes {
                chosen: None,
                otherwise: PermissionMode::Bypass,
                runs_auto: true,
            },
        )
        .await;
    }

    pub(in crate::app) async fn work_request(
        &self,
        bots: &Bots,
        who: AccountId,
        id: u64,
        request: &str,
        arguments: Value,
        modes: super::Modes,
    ) {
        use rho_sdk::{
            model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall},
            provider::{ScriptedProvider, ScriptedTurn},
            Rho, SessionOptions,
        };
        let account = bots.state().record.discord().unwrap().account;
        let text = format!("<@{account}> {request}");
        let session = rho_sdk::SessionId::from_string("channel").unwrap();
        let ask = self.turn_on(bots, self.wrote(id, who, CHANNEL, &text), session.as_str());
        let channel = bots.channel_session(CHANNEL, &session);
        channel.turn_began(super::Asker::At(ask.clone()));
        let mut tools = crate::tools::sdk_registry::AppToolSet::disabled();
        tools.add_channel_tools(&channel, /*pull_requests*/ None, &Default::default());
        let call = ToolCall::new("proposal".into(), "start_work".into(), arguments);
        let reply = |block| ScriptedTurn::completed(ModelResponse::Assistant(vec![block]));
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            [
                reply(ContentBlock::ToolCall(call)),
                reply(ContentBlock::Text("Asked".into())),
            ],
        );
        let runtime = tools
            .tools()
            .iter()
            .cloned()
            .fold(Rho::builder().provider(provider), |builder, tool| {
                builder.tool_shared(tool)
            })
            .build()
            .unwrap();
        let model = runtime.session(SessionOptions::new()).await.unwrap();
        model.complete(text).await.unwrap();
        bots.answered(CHANNEL, &ask);
        bots.turn_with_work_was(CHANNEL, super::TurnWas::Finished, Some(modes));
    }

    /// Has the only work of [`CHANNEL`] be on a linked machine, which it
    /// returns.
    pub(in crate::app) fn on_linked_machine(&self, bots: &Bots) -> DaemonIdentity {
        let id = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let machine = DaemonIdentity::new(id, "mac");
        bots.change_channel(CHANNEL, |channel| {
            channel.works[0].work.there = Some(There {
                machine: machine.clone(),
                shown: "~/shop".to_owned(),
            });
        });
        machine
    }

    pub(in crate::app) fn require_work_approval(&self, bots: &Bots, required: bool) {
        let revision = bots.state().record.discord().unwrap().channels[&CHANNEL]
            .work_approval
            .revision
            .clone();
        bots.set_work_approval(CHANNEL, &revision, required)
            .unwrap();
    }

    pub(super) fn require_post_approval(&self, bots: &Bots, required: bool) {
        let revision = bots.state().record.discord().unwrap().channels[&CHANNEL]
            .post_approval
            .revision
            .clone();
        bots.set_post_approval(CHANNEL, &revision, required)
            .unwrap();
    }

    /// John @s the bot in [`CHANNEL`].
    pub(in crate::app) fn asks(&self, bots: &Bots, id: u64) {
        bots.hear(self.at(id, JOHN, CHANNEL));
    }

    /// `who` writes `text`, as [`Self::at`] an @.
    pub(super) fn wrote(&self, id: u64, who: AccountId, place: ChannelId, text: &str) -> Event {
        let mentions = [BOT, ROBOT]
            .into_iter()
            .filter(|user| {
                text.contains(&format!("<@{user}>")) || text.contains(&format!("<@!{user}>"))
            })
            .map(|user| json!({ "id": user, "username": name_of(user) }))
            .collect::<Vec<_>>();
        let message = json!({
            "id": id.to_string(), "channel_id": place, "type": 0,
            "author": { "id": who, "username": name_of(who), "bot": who == ROBOT },
            "content": text, "mentions": mentions,
        });
        let mut world = self.world();
        let messages = world.messages.entry(place).or_default();
        messages.insert(0, message.clone());
        Event::Message {
            channel: place,
            message,
        }
    }

    /// Has the message of `event`, and the history's, come with a picture of
    /// 4 by 2 pixels at `path`.
    pub(super) fn with_picture(&self, mut event: Event, path: &str) -> Event {
        let Event::Message { channel, message } = &mut event else {
            panic!("no message")
        };
        message["attachments"] = json!([attachment(path)]);
        let mut world = self.world();
        let messages = world.messages.get_mut(channel).unwrap();
        let old = messages.iter_mut().find(|old| old["id"] == message["id"]);
        *old.unwrap() = message.clone();
        world.files.insert(path.to_owned(), png(4, 2));
        drop(world);
        event
    }

    /// The @ of `event` waits, and a turn of `session` takes it.
    pub(super) fn turn_on(&self, bots: &Bots, event: Event, session: &str) -> Ask {
        bots.hear(event);
        if bots.session_of(CHANNEL).unwrap().as_deref() != Some(session) {
            bots.set_session(CHANNEL, session).unwrap();
        }
        let ask = bots.next_ask(CHANNEL).unwrap().expect("an @ waits");
        assert!(bots.take_ask(CHANNEL, &ask, session).unwrap());
        ask
    }

    /// A session of the channel in a turn that answers John's @ `id`.
    pub(in crate::app) fn answering(&self, bots: &Bots, id: u64) -> super::ChannelSession {
        let ask = self.turn_on(bots, self.at(id, JOHN, CHANNEL), "channel");
        let session = rho_sdk::SessionId::from_string("channel").unwrap();
        let session = bots.channel_session(CHANNEL, &session);
        session.turn_began(super::Asker::At(ask));
        session
    }

    /// What the bot posted, by its text.
    pub(in crate::app) fn said(&self) -> Vec<String> {
        let text = |(_, post): &(ChannelId, Value)| post["content"].as_str().unwrap().to_owned();
        self.world().posted.iter().map(text).collect()
    }
}

fn name_of(who: AccountId) -> &'static str {
    match who {
        OWNER => "matt",
        BOT => "matt-rho",
        JOHN => "john",
        ROBOT => "robot",
        _ => "mallory",
    }
}

/// A picture on Discord's file host, as a message has it.
pub(super) fn attachment(path: &str) -> Value {
    json!({
        "id": path, "filename": "shot.png", "size": 100, "content_type": "image/png",
        "url": format!("https://cdn.discordapp.com{path}?ex=1"),
    })
}

pub(super) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

pub(super) fn ask(id: u64, thread: Option<ChannelId>, asker: AccountId, level: Level) -> Ask {
    Ask {
        live: None,
        message: MessageId(id),
        thread,
        asker,
        level,
    }
}

/// Every @ that waits in [`CHANNEL`], taken.
pub(super) fn take_all(bots: &Bots) -> Vec<Ask> {
    let taken = bots.change(|record, _| {
        let channel = record.discord_mut().unwrap().channels.get_mut(&CHANNEL);
        Ok(std::mem::take(&mut channel.unwrap().waiting))
    });
    taken.unwrap()
}

/// Answers the one request of `stream`.
async fn answer(stream: TcpStream, world: Arc<Mutex<World>>) {
    let mut stream = BufReader::new(stream);
    let mut head = Vec::new();
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        head.push(line.trim().to_ascii_lowercase());
    }
    let length = head
        .iter()
        .find_map(|line| line.strip_prefix("content-length: "));
    let mut body = vec![0; length.map_or(0, |length| length.parse().unwrap())];
    stream.read_exact(&mut body).await.unwrap();
    if let Some(path) = head[0].strip_prefix("get /attachments/") {
        let path = format!("/attachments/{}", path.split(' ').next().unwrap());
        assert!(!head.iter().any(|line| line.starts_with("authorization")));
        let file = {
            let mut world = world.lock().unwrap();
            world.downloaded.push(path.clone());
            world.files.get(&path).cloned()
        };
        let status = if file.is_some() { 200 } else { 404 };
        let file = file.unwrap_or_default();
        let head = format!(
            "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            file.len()
        );
        let _ = stream.write_all(&[head.as_bytes(), &file].concat()).await;
        return;
    }
    let signed = if head.contains(&format!("authorization: bot {TOKEN}")) {
        Some(BOT)
    } else if head
        .iter()
        .any(|line| line == "authorization: bot second-token")
    {
        Some(ROBOT)
    } else {
        None
    };
    if head[0].contains("/messages") {
        let meanwhile = world.lock().unwrap().meanwhile.take();
        meanwhile.into_iter().for_each(|happens| happens());
    }
    // A server in front of the real one may refuse a write that doesn't say
    // how long it is.
    let is_unmeasured = length.is_none() && !head[0].starts_with("get ");
    let (status, answer) = match signed {
        _ if is_unmeasured => (411, json!({})),
        Some(bot) => world.lock().unwrap().answer(&head[0], &body, bot),
        None => (401, json!({})),
    };
    if head[0].starts_with("get /api/v10/users/@me ") {
        let stall = world.lock().unwrap().stall_profile.take();
        if let Some(started) = stall {
            started.send(()).unwrap();
            let _ = stream.read_u8().await;
            return;
        }
    }
    let answer = answer.to_string();
    let head = format!(
        "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        answer.len()
    );
    let _ = stream.write_all((head + &answer).as_bytes()).await;
}

fn replies(post: &[u8]) -> bool {
    serde_json::from_slice(post).is_ok_and(|post: Value| post["message_reference"].is_object())
}

fn id_of(message: &Value) -> u64 {
    message["id"].as_str().unwrap().parse().unwrap()
}

impl World {
    fn answer(&mut self, request: &str, body: &[u8], bot: AccountId) -> (u16, Value) {
        if let Some(error) = self.down {
            return (error, json!({}));
        }
        let mut words = request.split(' ');
        let (method, target) = (words.next().unwrap(), words.next().unwrap());
        let target = target.strip_prefix("/api/v10").unwrap();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        self.asked.push(format!("{method} {path}"));
        let before = query
            .split('&')
            .find_map(|part| part.strip_prefix("before="));
        let name = |id| {
            let last = self.messages.get(&id).map(|all| &all[0]["id"]);
            json!({ "id": id, "type": 0, "name": "agents", "guild_id": SERVER, "last_message_id": last })
        };
        let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
        let answer = match parts[..] {
            ["applications", _] if bot == ROBOT => {
                let mut second = app("10");
                second["bot"]["id"] = json!(ROBOT);
                second
            }
            ["applications", _] => {
                if method == "patch" {
                    let change: Value = serde_json::from_slice(body).unwrap();
                    self.app["flags"] = change["flags"].clone();
                }
                self.app.clone()
            }
            ["users", "@me"] => {
                if method == "patch" {
                    self.profile_changes
                        .push(serde_json::from_slice(body).unwrap());
                    if let Some(code) = self.refuses {
                        return (403, json!({ "code": code }));
                    }
                    self.profile["avatar"] = json!("uploaded");
                }
                self.profile.clone()
            }
            ["users", "@me", "guilds"] => json!([{ "id": SERVER, "name": "Lunar" }]),
            ["users", id] => json!({ "id": id, "username": "john" }),
            ["guilds", SERVER] => json!({ "id": SERVER, "name": "Lunar" }),
            ["guilds", SERVER, "members", "3"] => json!({ "user": self.member }),
            ["guilds", _, "members", _] => return (404, json!({})),
            ["guilds", _, "channels"] => json!([name(CHANNEL), name(OTHER)]),
            ["guilds", ..] => json!({ "threads": self.open }),
            ["channels", id] => name(ChannelId(id.parse().unwrap())),
            ["channels", _, "threads", ..] | ["channels", _, "messages", _] if self.no_history => {
                return (403, json!({}))
            }
            // As Discord does.
            ["channels", _, "messages"] if self.no_history && method == "get" => json!([]),
            ["channels", _, "threads", ..] => {
                let from = before.map_or(0, |at| {
                    let at = at.replace("%3a", ":");
                    let is_older = |thread: &Value| {
                        let archived = thread["thread_metadata"]["archive_timestamp"].as_str();
                        archived.unwrap().to_ascii_lowercase() < at
                    };
                    let older = self.archived.iter().position(is_older);
                    older.unwrap_or(self.archived.len())
                });
                let rest = &self.archived[from..];
                let page = &rest[..rest.len().min(100)];
                json!({ "threads": page, "has_more": rest.len() > 100 })
            }
            ["channels", "404", "messages"] => return (404, json!({})),
            ["channels", id, "typing"] => {
                assert!(method == "post" && !id.is_empty());
                return (204, Value::Null);
            }
            ["channels", id, "messages", message] => {
                let all = self.messages.get(&ChannelId(id.parse().unwrap()));
                let found = |found: &&Value| found["id"] == message;
                match all.into_iter().flatten().find(found) {
                    Some(message) => message.clone(),
                    None => return (404, json!({})),
                }
            }
            ["channels", ..] if self.refuses.is_some() && method != "get" => {
                return (403, json!({ "code": self.refuses }))
            }
            ["channels", _, "messages", _, "reactions", ..] => {
                self.reactions.push(path.to_owned());
                return (204, Value::Null);
            }
            // A reply shows an older message.
            ["channels", _, "messages"] if self.no_history && replies(body) => {
                return (400, json!({}))
            }
            ["channels", _, "messages"] if method == "post" && self.rate_limit_posts => {
                return (429, json!({ "retry_after": 0.0 }))
            }
            ["channels", id, "messages"] if method == "post" => {
                let place = ChannelId(id.parse().unwrap());
                let body = std::str::from_utf8(body).unwrap();
                let payload = if body.starts_with("--rho-") {
                    let (boundary, _) = body.split_once("\r\n").unwrap();
                    let mut parts = body.split(boundary).skip(1).map(|part| {
                        let (_, data) = part.split_once("\r\n\r\n").unwrap();
                        data.strip_suffix("\r\n").unwrap()
                    });
                    let payload = parts.next().unwrap();
                    self.file = Some(parts.next().unwrap().to_owned());
                    payload
                } else {
                    body
                };
                let post: Value = serde_json::from_str(payload).unwrap();
                let messages = self.messages.entry(place).or_default();
                let is_same = |old: &&Value| old["nonce"] == post["nonce"];
                if let Some(old) = messages.iter().find(is_same) {
                    return (200, old.clone());
                }
                self.posted.push((place, post.clone()));
                let last = messages.first().map_or(0, id_of);
                let message = json!({
                    "id": (last + 1).to_string(), "channel_id": place, "type": 0,
                    "author": { "id": bot, "username": name_of(bot), "bot": true },
                    "content": post["content"], "mentions": [], "nonce": post["nonce"],
                    "referenced_message": messages
                        .iter()
                        .find(|to| to["id"] == post["message_reference"]["message_id"]),
                });
                messages.insert(0, message.clone());
                if self.lose_receipt {
                    return (200, json!({}));
                }
                message
            }
            ["channels", id, "messages"] => {
                let all = self.messages.get(&ChannelId(id.parse().unwrap()));
                let all = all.map(Vec::as_slice).unwrap_or_default();
                let before = before.map_or(u64::MAX, |before| before.parse().unwrap());
                let page = all
                    .iter()
                    .filter(|message| id_of(message) < before)
                    .take(100);
                json!(page.collect::<Vec<_>>())
            }
            _ => return (404, json!({})),
        };
        (200, answer)
    }
}
