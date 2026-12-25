//! A Discord on loopback for the bot's tests: its HTTP API. What the live
//! connection brings is given to the bot by the tests themselves.

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use rho_protocol::SecretValue;
use rho_providers::credentials::MemoryCredentialStore;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
};

use super::{
    discord::{gateway::Event, wire::Guild, Hosts},
    ids::{AccountId, ChannelId, MessageId},
    record::{Ask, Level},
    service::Bots,
};

pub(super) const TOKEN: &str = "fake-token";
pub(super) const CHANNEL: ChannelId = ChannelId(100);
pub(super) const OTHER: ChannelId = ChannelId(101);
pub(super) const OWNER: AccountId = AccountId(1);
pub(super) const BOT: AccountId = AccountId(2);
pub(super) const JOHN: AccountId = AccountId(3);
const SERVER: &str = "50";
/// How long a wake that is due may take, on however busy a machine.
pub(super) const TRIPWIRE: Duration = Duration::from_secs(30);

/// What the fake answers with; tests change it as people would.
pub(super) struct World {
    pub(super) app: Value,
    messages: HashMap<ChannelId, Vec<Value>>,
    pub(super) open: Vec<Value>,
    /// The last archived first.
    pub(super) archived: Vec<Value>,
    pub(super) asked: Vec<String>,
    /// Answers nothing but errors.
    pub(super) down: bool,
    /// Happens as messages are next asked for.
    pub(super) meanwhile: Option<Box<dyn FnOnce() + Send>>,
}

pub(super) struct Fake {
    address: SocketAddr,
    world: Arc<Mutex<World>>,
    pub(super) credentials: Arc<MemoryCredentialStore>,
    folder: tempfile::TempDir,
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

impl Fake {
    pub(super) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let world = Arc::new(Mutex::new(World {
            app: app("9"),
            messages: HashMap::new(),
            open: Vec::new(),
            archived: Vec::new(),
            asked: Vec::new(),
            down: false,
            meanwhile: None,
        }));
        let served = Arc::clone(&world);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(answer(stream, Arc::clone(&served)));
            }
        });
        Self {
            address,
            world,
            credentials: Arc::default(),
            folder: tempfile::tempdir().unwrap(),
        }
    }

    pub(super) fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    pub(super) fn file(&self) -> PathBuf {
        self.folder.path().join("bot.json")
    }

    /// The daemon's bot, as one that starts finds it.
    pub(super) fn bots(&self) -> Bots {
        Bots::at(
            Hosts::fake(self.address),
            self.folder.path(),
            self.folder.path(),
            Arc::clone(&self.credentials) as _,
            Box::new(|_| None),
        )
    }

    /// A bot in [`CHANNEL`], where John can ask, connected and read so far.
    pub(super) async fn in_channel(&self) -> Bots {
        let bots = self.bots();
        bots.add(&SecretValue::new(TOKEN)).await.unwrap();
        self.connect(&bots);
        bots.add_channel(CHANNEL).await.unwrap();
        self.read(&bots).await;
        let ask = rho_protocol::BotLevel::Ask;
        bots.set_level(CHANNEL, JOHN, ask).await.unwrap();
        self.world().asked.clear();
        bots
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
        let message = json!({
            "id": id.to_string(), "channel_id": place, "type": 0,
            "author": { "id": who, "username": "john" },
            "content": format!("<@{BOT}> look"), "mentions": [{ "id": BOT }],
        });
        let mut world = self.world();
        let messages = world.messages.entry(place).or_default();
        messages.insert(0, message.clone());
        Event::Message {
            channel: place,
            message,
        }
    }
}

pub(super) fn ask(id: u64, thread: Option<ChannelId>, asker: AccountId, level: Level) -> Ask {
    Ask {
        message: MessageId(id),
        thread,
        asker,
        level,
    }
}

/// Every @ that waits in [`CHANNEL`], taken.
pub(super) fn take_all(bots: &Bots) -> Vec<Ask> {
    std::iter::from_fn(|| bots.take_ask(CHANNEL).unwrap()).collect()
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
    let signed = head.contains(&format!("authorization: bot {TOKEN}"));
    if head[0].contains("/messages") {
        let meanwhile = world.lock().unwrap().meanwhile.take();
        meanwhile.into_iter().for_each(|happens| happens());
    }
    let (status, answer) = match signed {
        true => world.lock().unwrap().answer(&head[0], &body),
        false => (401, json!({})),
    };
    let answer = answer.to_string();
    let head = format!(
        "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        answer.len()
    );
    let _ = stream.write_all((head + &answer).as_bytes()).await;
}

impl World {
    fn answer(&mut self, request: &str, body: &[u8]) -> (u16, Value) {
        if self.down {
            return (500, json!({}));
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
            ["applications", _] => {
                if method == "patch" {
                    let change: Value = serde_json::from_slice(body).unwrap();
                    self.app["flags"] = change["flags"].clone();
                }
                self.app.clone()
            }
            ["users", "@me", "guilds"] => json!([{ "id": SERVER, "name": "Lunar" }]),
            ["users", id] => json!({ "id": id, "username": "john" }),
            ["guilds", _, "channels"] => json!([name(CHANNEL), name(OTHER)]),
            ["guilds", ..] => json!({ "threads": self.open }),
            ["channels", id] => name(ChannelId(id.parse().unwrap())),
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
            ["channels", id, "messages"] => {
                let all = self.messages.get(&ChannelId(id.parse().unwrap()));
                let all = all.map(Vec::as_slice).unwrap_or_default();
                let id = |message: &Value| message["id"].as_str().unwrap().parse::<u64>().unwrap();
                let before = before.map_or(u64::MAX, |before| before.parse().unwrap());
                let page = all.iter().filter(|message| id(message) < before).take(100);
                json!(page.collect::<Vec<_>>())
            }
            _ => return (404, json!({})),
        };
        (200, answer)
    }
}
