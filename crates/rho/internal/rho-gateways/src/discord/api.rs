//! Discord's HTTP API, one request at a time, at the pace its answers ask
//! for.

use std::{collections::HashMap, time::Duration};

use reqwest::{
    header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE},
    Method, RequestBuilder, Response, StatusCode,
};
use rho_protocol::SecretValue;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::json;
use tokio::{sync::Mutex, time::Instant};

use super::{
    ids::{AccountId, ApplicationId, ChannelId, MessageId, ServerId},
    post::{Place, Post, FILE},
    wire::{Application, Attachment, Channel, Guild, Message, Threads, User},
    Hosts, ANSWER_WITHIN, MAX_ANSWER_BYTES,
};

type Current<'a> = &'a (dyn Fn() -> bool + Send + Sync);

enum Picture<'a> {
    Fill(Option<&'a [u8]>),
    Replace(&'a [u8]),
}

#[derive(Clone, Copy)]
enum Policy<'a> {
    Ordinary,
    Once(Current<'a>),
    /// Allow an in-flight gateway request to finish, but never retry.
    Setup(Current<'a>),
}

/// Lets the bot read what messages say: the app's setting for a bot on
/// fewer than 100 servers, and the one Discord grants larger ones.
const READS_TEXT: u64 = 1 << 19;
const READS_TEXT_GRANTED: u64 = 1 << 18;
/// The settings the API lets an app change, all of which a change replaces.
const CHANGEABLE: u64 = 1 << 13 | 1 << 15 | READS_TEXT;

/// The most messages one request answers.
pub(super) const PAGE: usize = 100;

/// The longest Rho waits for its next turn to ask.
//
// Discord's limits reset after 1 to 60 s in the try's headers; a longer wait
// is a ban, which whoever asked should hear of instead.
const MAX_PAUSE: Duration = Duration::from_secs(60);

/// How often a request is sent, when Discord says it came too soon although
/// Rho waited as the last answer asked.
const TRIES: u32 = 3;

/// Why Discord gave no answer to use.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error("Discord refused the token")]
    BadToken,
    /// Discord says so for what isn't there and for what the bot can't see.
    #[error("Discord doesn't show that to the bot")]
    NotShown,
    #[error("Discord shows the bot no member {0} on that server")]
    NoMember(AccountId),
    #[error("Discord asks to wait {} seconds before the next request", .0.as_secs())]
    TooSoon(Duration),
    /// To write there. Discord says nothing so clear of what it can't read.
    #[error("the bot has no permission for that there")]
    NotAllowed,
    /// It would be the same again.
    #[error("Discord did not take that: {0}")]
    Refused(String),
    #[error("could not reach Discord: {0}")]
    Unreachable(String),
}

#[derive(PartialEq, Eq)]
pub struct Audience {
    pub application: ApplicationId,
    pub owner: AccountId,
    pub bot: AccountId,
    pub username: String,
    pub server: String,
    pub channel: String,
    pub members: Vec<Member>,
}

/// A person or a bot on the server.
#[derive(PartialEq, Eq)]
pub struct Member {
    pub id: AccountId,
    pub name: String,
    pub bot: bool,
}

/// The API as the bot of one token.
pub struct Api {
    /// Opens the live connection too, so that one set of proxy and
    /// certificate rules holds for both.
    pub(super) http: reqwest::Client,
    one_shot: reqwest::Client,
    pub(super) hosts: Hosts,
    pub(super) token: SecretValue,
    /// The header that signs each request as the bot.
    signed: HeaderValue,
    /// When each route may be asked again; held while a request is out.
    free_at: Mutex<HashMap<String, Instant>>,
}

#[derive(Deserialize)]
struct GatewayBot {
    url: String,
    session_start_limit: StartLimit,
}

#[derive(Deserialize)]
struct StartLimit {
    remaining: u64,
    /// Milliseconds.
    reset_after: u64,
}

#[derive(Deserialize)]
struct SlowDown {
    retry_after: f64,
    #[serde(default)]
    global: bool,
}

/// The route all requests wait for once Discord limits the bot as a whole.
const EVERY_ROUTE: &str = "";

impl Api {
    pub fn new(
        hosts: Hosts,
        token: SecretValue,
        upgrade: fn() -> reqwest::ClientBuilder,
        version: &str,
    ) -> Result<Self, ApiError> {
        let mut signed = HeaderValue::from_str(&format!("Bot {}", token.expose()))
            .map_err(|_| ApiError::BadToken)?;
        // So that no library logs it.
        signed.set_sensitive(true);
        let client = || {
            upgrade()
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(format!(
                    "DiscordBot (https://github.com/matthewyjiang/rho, {version})"
                ))
                // Of an answer; a connection that was upgraded has none.
                .timeout(ANSWER_WITHIN)
        };
        let http = client().build().map_err(unreachable)?;
        let one_shot = client()
            .retry(reqwest::retry::never())
            .build()
            .map_err(unreachable)?;
        Ok(Self {
            http,
            one_shot,
            hosts,
            token,
            signed,
            free_at: Mutex::default(),
        })
    }

    /// The app the token is of.
    pub async fn application(&self) -> Result<Application, ApiError> {
        self.get("/applications/@me", "").await
    }

    /// Best effort after setup. Unlike a message author, the profile must
    /// explicitly say the bot has no picture before we may give it one.
    pub async fn fill_picture(&self, account: AccountId, png: Option<&[u8]>, current: Current<'_>) {
        let _ = self.picture(account, Picture::Fill(png), current).await;
    }

    /// With consent to replace even a picture already on Discord.
    pub async fn replace_picture(
        &self,
        account: AccountId,
        png: &[u8],
        current: Current<'_>,
    ) -> Result<(), ApiError> {
        self.picture(account, Picture::Replace(png), current).await
    }

    async fn picture(
        &self,
        account: AccountId,
        picture: Picture<'_>,
        current: Current<'_>,
    ) -> Result<(), ApiError> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};

        #[derive(Deserialize)]
        struct Profile {
            id: String,
            bot: bool,
            avatar: serde_json::Value,
            // Require named fields, not a positional JSON array.
            #[serde(flatten)]
            _other: HashMap<String, serde::de::IgnoredAny>,
        }

        let policy = Policy::Setup(current);
        let profile: Profile = self.once("/users/@me", policy).await?;
        if !profile.bot || profile.id != account.to_string() {
            return Err(ApiError::Refused("the token isn't for this bot".to_owned()));
        }
        let png = match picture {
            Picture::Replace(png) => png,
            Picture::Fill(Some(png)) if profile.avatar.is_null() => png,
            Picture::Fill(_) => return Ok(()),
        };
        let avatar = format!("data:image/png;base64,{}", STANDARD.encode(png));
        let request = self
            .request(Method::PATCH, "/users/@me", "")
            .json(&json!({ "avatar": avatar }));
        let response = self.answer("PATCH /users/@me", request, policy).await?;
        match response.status() {
            status if status.is_success() => Ok(()),
            StatusCode::BAD_REQUEST => Err(ApiError::Refused("it rejected the picture".to_owned())),
            status => Err(refused(status)),
        }
    }

    /// Turns on that the bot reads what messages say, unless `app` has it.
    pub async fn turn_on_text(&self, app: &Application) -> Result<(), ApiError> {
        if app.flags & (READS_TEXT | READS_TEXT_GRANTED) != 0 {
            return Ok(());
        }
        let route = "/applications/@me";
        let change = json!({ "flags": app.flags & CHANGEABLE | READS_TEXT });
        let request = self.request(Method::PATCH, route, "").json(&change);
        self.send::<Application>("PATCH /applications/@me", request)
            .await
            .map(drop)
    }

    /// The servers the bot is on.
    //
    // All of them: an answer has up to 200, and a bot on 100 needs Discord's
    // review to read what messages say.
    pub async fn servers(&self) -> Result<Vec<Guild>, ApiError> {
        self.get("/users/@me/guilds", "").await
    }

    /// The text channels of `server` the bot can see.
    pub async fn channels(&self, server: ServerId) -> Result<Vec<Channel>, ApiError> {
        let mut channels: Vec<Channel> =
            self.get(&format!("/guilds/{server}/channels"), "").await?;
        channels.retain(Channel::is_text);
        Ok(channels)
    }

    pub async fn channel(&self, channel: ChannelId) -> Result<Channel, ApiError> {
        self.get(&format!("/channels/{channel}"), "").await
    }

    pub async fn account(&self, account: AccountId) -> Result<User, ApiError> {
        let request = self.request(Method::GET, &format!("/users/{account}"), "");
        self.send("GET /users", request).await
    }

    /// Read the identities for one decision without waiting or retrying.
    pub async fn audience(
        &self,
        server: ServerId,
        channel: ChannelId,
        members: &[AccountId],
        current: Current<'_>,
    ) -> Result<Audience, ApiError> {
        #[derive(Deserialize)]
        struct Found {
            user: User,
        }
        let policy = Policy::Once(current);
        let app: Application = self.once("/applications/@me", policy).await?;
        let guild: Guild = self.once(&format!("/guilds/{server}"), policy).await?;
        let room: Channel = self.once(&format!("/channels/{channel}"), policy).await?;
        let changed =
            || ApiError::Refused("check the bot, linked channel and member IDs".to_owned());
        let bot = app.bot.filter(|user| user.bot).ok_or_else(changed)?;
        if app.team.is_some()
            || guild.id != server
            || room.id != channel
            || !room.is_text()
            || room.guild_id != Some(server)
        {
            return Err(changed());
        }
        let mut verified = Vec::new();
        for &id in members {
            let path = format!("/guilds/{server}/members/{id}");
            let Found { user } = match self.once(&path, policy).await {
                Err(ApiError::NotShown) => return Err(ApiError::NoMember(id)),
                found => found?,
            };
            if user.id != id || user.username.trim().is_empty() {
                return Err(ApiError::NoMember(id));
            }
            verified.push(Member {
                id,
                name: user.username,
                bot: user.bot,
            });
        }
        Ok(Audience {
            application: app.id,
            owner: app.owner.ok_or_else(changed)?.id,
            bot: bot.id,
            username: bot.username,
            server: guild.name.ok_or_else(changed)?,
            channel: room.name.ok_or_else(changed)?,
            members: verified,
        })
    }

    async fn once<T: DeserializeOwned>(
        &self,
        path: &str,
        policy: Policy<'_>,
    ) -> Result<T, ApiError> {
        let request = self.request(Method::GET, path, "");
        let response = self.answer(&format!("GET {path}"), request, policy).await?;
        match response.status() {
            status if status.is_success() => read(response).await,
            status => Err(refused(status)),
        }
    }

    pub async fn recent(&self, channel: ChannelId) -> Result<Vec<Message>, ApiError> {
        self.messages(channel, /*before*/ None).await
    }

    /// The newest [`PAGE`] messages of `channel` before `before`, or of all,
    /// newest first.
    pub(super) async fn messages(
        &self,
        channel: ChannelId,
        before: Option<MessageId>,
    ) -> Result<Vec<Message>, ApiError> {
        let before = before.map_or(String::new(), |before| format!("&before={before}"));
        self.get(
            &format!("/channels/{channel}/messages"),
            &format!("?limit={PAGE}{before}"),
        )
        .await
    }

    pub async fn message(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> Result<Message, ApiError> {
        let path = format!("/channels/{channel}/messages/{message}");
        let request = self.request(Method::GET, &path, "");
        self.send("GET /channels/messages", request).await
    }

    pub async fn post(&self, place: Place, post: &Post) -> Result<(), ApiError> {
        self.post_message(place, post, Policy::Ordinary)
            .await
            .map(drop)
    }

    pub async fn post_once(
        &self,
        place: Place,
        post: &Post,
        bot: AccountId,
        current: Current<'_>,
    ) -> Result<MessageId, ApiError> {
        #[derive(Deserialize)]
        struct Receipt {
            id: MessageId,
            channel_id: ChannelId,
            author: User,
            nonce: String,
            content: String,
        }
        let response = self
            .post_message(place, post, Policy::Once(current))
            .await?;
        let sent: Receipt = read(response).await?;
        if sent.id.0 == 0
            || sent.channel_id != place.channel
            || sent.author.id != bot
            || sent.content != post.text
            || sent.nonce != post.nonce
        {
            return Err(ApiError::Unreachable("unconfirmed message".to_owned()));
        }
        Ok(sent.id)
    }

    async fn post_message(
        &self,
        place: Place,
        post: &Post,
        policy: Policy<'_>,
    ) -> Result<Response, ApiError> {
        let route = format!("/channels/{}/messages", place.channel);
        let request = self.request(Method::POST, &route, "");
        let body = post.body(place);
        let request = match &post.whole {
            None => request.json(&body),
            Some(whole) => {
                let (kind, form) = with_file(&body.to_string(), whole);
                request.header(CONTENT_TYPE, kind).body(form)
            }
        };
        self.write(&format!("POST {route}"), request, policy).await
    }

    /// Reacts to `message` in `place` with `emoji`.
    pub async fn react(
        &self,
        place: ChannelId,
        message: MessageId,
        emoji: &str,
    ) -> Result<(), ApiError> {
        // One part of the path, whatever is in it.
        let emoji: String = url::form_urlencoded::byte_serialize(emoji.as_bytes()).collect();
        let route = format!("/channels/{place}/messages/{message}/reactions/{emoji}/@me");
        let request = self.bodiless(Method::PUT, &route);
        self.write(
            "PUT /channels/messages/reactions",
            request,
            Policy::Ordinary,
        )
        .await
        .map(drop)
    }

    /// Shows for about ten seconds that the bot is writing in `channel`.
    pub async fn typing(&self, channel: ChannelId) -> Result<(), ApiError> {
        let route = format!("/channels/{channel}/typing");
        let request = self.bodiless(Method::POST, &route);
        self.write(&format!("POST {route}"), request, Policy::Ordinary)
            .await
            .map(drop)
    }

    /// What `attachment` says, if it is text of at most `room` bytes.
    pub async fn text_of(&self, attachment: &Attachment, room: usize) -> Option<String> {
        const NO_TEXT: [&str; 3] = ["image/", "video/", "audio/"];
        let kind = attachment.content_type.as_deref().unwrap_or_default();
        let is_small = usize::try_from(attachment.size).is_ok_and(|size| size <= room);
        if !is_small || NO_TEXT.iter().any(|no_text| kind.starts_with(no_text)) {
            return None;
        }
        String::from_utf8(self.download(attachment, room).await?).ok()
    }

    /// The bytes of `attachment`, if there are at most `room`. Asked of
    /// Discord's own file hosts, without the token.
    pub async fn download(&self, attachment: &Attachment, room: usize) -> Option<Vec<u8>> {
        let url = self.hosts.file(&attachment.url)?;
        let mut response = self.http.get(url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            // Its size is only what the message says.
            if bytes.len() + chunk.len() > room {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        Some(bytes)
    }

    /// The threads of `server` that are open.
    pub(super) async fn open_threads(&self, server: ServerId) -> Result<Vec<Channel>, ApiError> {
        let threads: Threads = self
            .get(&format!("/guilds/{server}/threads/active"), "")
            .await?;
        Ok(threads.threads)
    }

    /// Public threads of `channel` archived before the time `before`, or of
    /// all, the last archived first.
    pub(super) async fn archived_threads(
        &self,
        channel: ChannelId,
        before: Option<&str>,
    ) -> Result<Threads, ApiError> {
        let before = before.map_or(String::new(), |before| {
            let encoded: String = url::form_urlencoded::byte_serialize(before.as_bytes()).collect();
            format!("&before={encoded}")
        });
        self.get(
            &format!("/channels/{channel}/threads/archived/public"),
            &format!("?limit={PAGE}{before}"),
        )
        .await
    }

    /// Where to open a new live connection, once Discord lets the bot.
    pub(super) async fn gateway(&self) -> Result<String, ApiError> {
        let gateway: GatewayBot = self.get("/gateway/bot", "").await?;
        let limit = gateway.session_start_limit;
        if limit.remaining == 0 {
            // One more would have Discord reset the token.
            return Err(ApiError::TooSoon(Duration::from_millis(limit.reset_after)));
        }
        self.hosts.gateway(&gateway.url).ok_or_else(|| {
            ApiError::Unreachable("it named a gateway that isn't one of its own".to_owned())
        })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &str) -> Result<T, ApiError> {
        self.send(
            &format!("GET {path}"),
            self.request(Method::GET, path, query),
        )
        .await
    }

    fn request(&self, method: Method, path: &str, query: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}{query}", self.hosts.api))
            .header(AUTHORIZATION, self.signed.clone())
    }

    /// Sends `request` once its `route` is free, and reads its answer.
    async fn send<T: DeserializeOwned>(
        &self,
        route: &str,
        request: RequestBuilder,
    ) -> Result<T, ApiError> {
        let response = self.answer(route, request, Policy::Ordinary).await?;
        match response.status() {
            status if status.is_success() => read(response).await,
            status => Err(refused(status)),
        }
    }

    /// A write without a body, whose length the client leaves out by itself.
    /// A server may refuse it then with a 411.
    fn bodiless(&self, method: Method, path: &str) -> RequestBuilder {
        self.request(method, path, "").header(CONTENT_LENGTH, 0)
    }

    /// Sends `request`, which writes something, and tells why Discord did not
    /// take it as far as whoever writes can act on that.
    async fn write(
        &self,
        route: &str,
        request: RequestBuilder,
        policy: Policy<'_>,
    ) -> Result<Response, ApiError> {
        #[derive(Deserialize)]
        struct Problem {
            code: u64,
        }

        let response = self.answer(route, request, policy).await?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let code = read(response).await.map_or(0, |Problem { code }| code);
        let why = match code {
            50013 => return Err(ApiError::NotAllowed),
            10008 => "the message is gone",
            10014 => "it knows no such emoji",
            30010 => "the message has too many reactions",
            90001 => "that account blocks the bot",
            _ => return Err(refused(status)),
        };
        Err(ApiError::Refused(why.to_owned()))
    }

    /// What Discord answers `request` once its `route` is free: that it did
    /// it, or why it never will.
    async fn answer(
        &self,
        route: &str,
        request: RequestBuilder,
        policy: Policy<'_>,
    ) -> Result<Response, ApiError> {
        // Don't queue an approved message behind another request or wait out
        // a rate limit: the remote identities were just verified.
        let mut free_at = match policy {
            Policy::Once(_) => self.free_at.try_lock().map_err(|_| {
                ApiError::Refused("another Discord request is in progress".to_owned())
            })?,
            Policy::Ordinary | Policy::Setup(_) => self.free_at.lock().await,
        };
        for _ in 0..TRIES {
            let now = Instant::now();
            free_at.retain(|_, free| *free > now);
            let free = free_at.get(EVERY_ROUTE).max(free_at.get(route)).copied();
            if let Some(free) = free {
                let pause = free - now;
                if !matches!(policy, Policy::Ordinary) || pause > MAX_PAUSE {
                    return Err(ApiError::TooSoon(pause));
                }
                tokio::time::sleep(pause).await;
            }
            let request = request
                .try_clone()
                .expect("no request here streams its body");
            let response = match policy {
                Policy::Ordinary => request.send().await.map_err(unreachable)?,
                Policy::Setup(current) => {
                    // Once Discord has a PATCH, abandoning the response could let an
                    // older request apply after its replacement. Drain to ANSWER_WITHIN.
                    if !current() {
                        return Err(ApiError::Refused("the picture changed".to_owned()));
                    }
                    let request = request.build().map_err(unreachable)?;
                    self.one_shot.execute(request).await.map_err(unreachable)?
                }
                Policy::Once(current) => {
                    let request = request.build().map_err(unreachable)?;
                    let mut sending =
                        std::pin::pin!(async { self.one_shot.execute(request).await });
                    std::future::poll_fn(|cx| {
                        if !current() {
                            return std::task::Poll::Ready(Err(ApiError::Refused(
                                "the send is no longer authorized".to_owned(),
                            )));
                        }
                        std::future::Future::poll(sending.as_mut(), cx).map_err(unreachable)
                    })
                    .await?
                }
            };
            if let Some(pause) = used_up(response.headers()) {
                free_at.insert(route.to_owned(), Instant::now() + pause);
            }
            match response.status() {
                StatusCode::UNAUTHORIZED => return Err(ApiError::BadToken),
                StatusCode::TOO_MANY_REQUESTS => {
                    // What stands in front of Discord says it in its own words.
                    let slow: SlowDown = read(response)
                        .await
                        .map_err(|_| ApiError::Unreachable("it asked to slow down".to_owned()))?;
                    let key = if slow.global { EVERY_ROUTE } else { route };
                    let pause = Duration::try_from_secs_f64(slow.retry_after).unwrap_or(MAX_PAUSE);
                    free_at.insert(key.to_owned(), Instant::now() + pause);
                    if !matches!(policy, Policy::Ordinary) {
                        return Err(ApiError::TooSoon(pause));
                    }
                }
                status
                    if status.is_success()
                        || status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT =>
                {
                    return Ok(response)
                }
                status => return Err(ApiError::Unreachable(format!("it answered {status}"))),
            }
        }
        Err(ApiError::Unreachable(format!(
            "it asked to slow down {TRIES} times in a row"
        )))
    }
}

fn refused(status: StatusCode) -> ApiError {
    match status {
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => ApiError::NotShown,
        status => ApiError::Refused(format!("it answered {status}")),
    }
}

/// How long until the route just asked is free again, once it is used up.
fn used_up(headers: &HeaderMap) -> Option<Duration> {
    let read = |name: &str| headers.get(name)?.to_str().ok();
    (read("x-ratelimit-remaining")? == "0")
        .then(|| read("x-ratelimit-reset-after")?.parse().ok())
        .flatten()
        .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
}

async fn read<T: DeserializeOwned>(mut response: Response) -> Result<T, ApiError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(ApiError::Unreachable(format!(
                "its answer is longer than {MAX_ANSWER_BYTES} bytes"
            )));
        }
        body.extend_from_slice(&chunk);
    }
    // What serde says quotes the answer, which may be someone's message.
    serde_json::from_slice(&body)
        .map_err(|_| ApiError::Refused("it answered something Rho can't read".to_owned()))
}

/// The form of a message with its file `whole`, and its content type. By
/// hand: reqwest's own can't be sent a second time.
fn with_file(message: &str, whole: &str) -> (String, String) {
    // Random, so that no text ends a part early.
    let boundary = format!("rho-{:032x}", rand::random::<u128>());
    let part = |head: &str, body: &str| {
        format!("--{boundary}\r\nContent-Disposition: form-data; {head}\r\n\r\n{body}\r\n")
    };
    let form = part(
        "name=\"payload_json\"\r\nContent-Type: application/json",
        message,
    ) + &part(
        &format!(
            "name=\"files[0]\"; filename=\"{FILE}\"\r\nContent-Type: text/markdown; charset=utf-8"
        ),
        whole,
    ) + &format!("--{boundary}--\r\n");
    (format!("multipart/form-data; boundary={boundary}"), form)
}

fn unreachable(error: reqwest::Error) -> ApiError {
    ApiError::Unreachable(why(error))
}

/// All that `error` says, but the address.
pub(super) fn why(error: reqwest::Error) -> String {
    format!("{:#}", anyhow::Error::from(error.without_url()))
}
