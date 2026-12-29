//! The live connection: signing in or resuming, its heartbeat, and what it
//! brings. It ends with why, and the bot opens the
//! next.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::{header, StatusCode, Upgraded};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use tokio::time::{interval_at, timeout, Instant};
use tokio_tungstenite::{
    tungstenite::{
        handshake::{client::generate_key, derive_accept_key},
        protocol::{Role, WebSocketConfig},
        Error as WsError, Message as WsMessage,
    },
    WebSocketStream,
};

use super::{
    super::ids::{ChannelId, ServerId},
    api::{why, Api, ApiError},
    wire::{Channel, Guild, Message, Threads},
    ANSWER_WITHIN, MAX_ANSWER_BYTES,
};

/// Servers and their channels, roles and threads; the messages in them; and
/// what those say.
const INTENTS: u64 = 1 << 0 | 1 << 9 | 1 << 15;

/// What resuming takes.
pub(in crate::app::bot) struct Session {
    id: String,
    /// Checked to be one of Discord's.
    url: String,
    seq: u64,
}

/// What the connection brings, as far as the bot follows it.
pub(in crate::app::bot) enum Event {
    /// A new session: what came before it must be read from the history.
    Ready,
    /// The last session goes on, and nothing was missed.
    Resumed,
    Server(Guild),
    /// The bot was removed from this server.
    ServerGone(ServerId),
    /// The channels of this server, or who sees them, changed.
    ServerChanged(ServerId),
    ThreadGone(ChannelId),
    Threads(Vec<Channel>),
    /// A message in `channel`, unread, as nobody may have added that.
    Message {
        channel: ChannelId,
        message: Incoming,
    },
}

/// The public threads known to this connection and their parent channels.
#[derive(Default)]
pub(in crate::app::bot) struct Routes(std::collections::HashMap<ChannelId, ChannelId>);

impl Routes {
    pub(in crate::app::bot) fn route(&self, at: ChannelId) -> (ChannelId, Option<ChannelId>) {
        match self.0.get(&at) {
            Some(of) => (*of, Some(at)),
            None => (at, None),
        }
    }

    pub(in crate::app::bot) fn forget(&mut self, thread: ChannelId) {
        self.0.remove(&thread);
    }

    /// Keeps which channel each public thread in `threads` is of.
    pub(in crate::app::bot) fn learn(&mut self, threads: &[Channel]) {
        let public = threads
            .iter()
            .filter_map(|thread| Some((thread.id, thread.thread_of()?)));
        self.0.extend(public);
    }
}

/// Only decode the body once the bot knows it follows the channel.
pub(in crate::app::bot) struct Incoming(Value);

impl Incoming {
    pub(in crate::app::bot) fn decode(self) -> Option<Message> {
        parse(self.0)
    }

    #[cfg(test)]
    pub(in crate::app::bot) fn fake(body: Value) -> Self {
        Self(body)
    }

    #[cfg(test)]
    pub(in crate::app::bot) fn body_mut(&mut self) -> &mut Value {
        &mut self.0
    }
}

/// Why a connection ended.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app::bot) enum Ended {
    /// Discord won't serve the bot, however often it is asked.
    Refused(String),
    /// Discord asks not to try before then.
    TooSoon(Duration),
    Lost(String),
}

impl From<ApiError> for Ended {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::BadToken => Self::Refused(BAD_TOKEN.to_owned()),
            ApiError::TooSoon(pause) => Self::TooSoon(pause),
            error => Self::Lost(error.to_string()),
        }
    }
}

const BAD_TOKEN: &str = "Discord doesn't know its token any more";

type Socket = WebSocketStream<Upgraded>;

#[derive(Deserialize)]
struct Frame {
    op: u8,
    #[serde(default)]
    d: Value,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
}

#[derive(Deserialize)]
struct Hello {
    /// Milliseconds.
    heartbeat_interval: u64,
}

#[derive(Deserialize)]
struct Ready {
    session_id: String,
    resume_gateway_url: String,
}

/// What a frame does to the connection.
enum Next {
    Beat,
    Acked,
    Nothing,
    End(Ended),
}

/// Opens a connection, resuming `session` if there is one, and hands `hear`
/// what it brings until it ends. `session` is then what may be resumed.
pub(in crate::app::bot) async fn run(
    api: &Api,
    session: &mut Option<Session>,
    mut hear: impl FnMut(Event),
) -> Ended {
    let (mut socket, beat_every) = match open(api, session).await {
        Ok(opened) => opened,
        Err(ended) => return ended,
    };
    let hello = match session {
        Some(session) => json!({ "op": 6, "d": {
            "token": api.token.expose(), "session_id": session.id, "seq": session.seq,
        }}),
        None => json!({ "op": 2, "d": {
            "token": api.token.expose(),
            "intents": INTENTS,
            "properties": { "os": std::env::consts::OS, "browser": "rho", "device": "rho" },
        }}),
    };
    if let Err(error) = send(&mut socket, &hello).await {
        return Ended::Lost(error);
    }
    // At a random point of the first interval, as Discord asks, so that not
    // all bots come back at once.
    let first = beat_every.mul_f64(rand::random::<f64>());
    let mut beat = interval_at(Instant::now() + first, beat_every);
    let mut acked = true;
    loop {
        let beats = tokio::select! {
            _ = beat.tick() => {
                if !acked {
                    return Ended::Lost("it stopped answering".to_owned());
                }
                true
            }
            frame = socket.next() => match next(frame, api, session, &mut hear) {
                Next::Beat => true,
                Next::Acked => {
                    acked = true;
                    false
                }
                Next::Nothing => false,
                Next::End(ended) => return ended,
            },
        };
        if beats {
            acked = false;
            let seq = session.as_ref().map(|session| session.seq);
            if let Err(error) = send(&mut socket, &json!({ "op": 1, "d": seq })).await {
                return Ended::Lost(error);
            }
        }
    }
}

/// A socket Discord greeted on, and how often it wants a heartbeat.
async fn open(api: &Api, session: &mut Option<Session>) -> Result<(Socket, Duration), Ended> {
    let url = match session {
        Some(session) => session.url.clone(),
        None => api.gateway().await?,
    };
    greet(api, &url).await.map_err(|why| {
        // Its address may be what fails; a new session reads the history.
        *session = None;
        Ended::Lost(why)
    })
}

/// Opens a WebSocket at `url` with the HTTP client of the API.
async fn upgrade(api: &Api, url: &str) -> Result<Socket, String> {
    let key = generate_key();
    let request = api
        .http
        .get(url)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, &key);
    let answer = request.send().await.map_err(why)?;
    if answer.status() != StatusCode::SWITCHING_PROTOCOLS {
        return Err(format!("it answered {}", answer.status()));
    }
    let accepted = answer.headers().get(header::SEC_WEBSOCKET_ACCEPT);
    if accepted.is_none_or(|accepted| *accepted != derive_accept_key(key.as_bytes())) {
        return Err("it answered as no WebSocket does".to_owned());
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_ANSWER_BYTES))
        .max_frame_size(Some(MAX_ANSWER_BYTES));
    let upgraded = answer.upgrade().await.map_err(why)?;
    Ok(WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(config)).await)
}

async fn greet(api: &Api, url: &str) -> Result<(Socket, Duration), String> {
    let late = |_| format!("no answer within {} seconds", ANSWER_WITHIN.as_secs());
    let mut socket = upgrade(api, url).await?;
    let greeting = timeout(ANSWER_WITHIN, socket.next()).await.map_err(late)?;
    let Some(Ok(WsMessage::Text(text))) = greeting else {
        return Err("it closed the connection at once".to_owned());
    };
    let hello: Hello = serde_json::from_str::<Frame>(&text)
        .ok()
        .filter(|frame| frame.op == 10)
        .and_then(|frame| parse(frame.d))
        .ok_or("it greeted with something Rho can't read")?;
    // Zero would beat without end.
    let beat_every = Duration::from_millis(hello.heartbeat_interval.max(1));
    Ok((socket, beat_every))
}

async fn send(socket: &mut Socket, frame: &Value) -> Result<(), String> {
    let sending = socket.send(WsMessage::text(frame.to_string()));
    match timeout(ANSWER_WITHIN, sending).await {
        Ok(sent) => sent.map_err(|error| error.to_string()),
        Err(_) => Err("it stopped listening".to_owned()),
    }
}

/// `data` as what Rho reads of it; `None` for one Discord sent otherwise
/// than it says. Not logged with why, which could quote someone's message.
fn parse<T: DeserializeOwned>(data: Value) -> Option<T> {
    serde_json::from_value(data).ok()
}

fn next(
    frame: Option<Result<WsMessage, WsError>>,
    api: &Api,
    session: &mut Option<Session>,
    hear: &mut impl FnMut(Event),
) -> Next {
    let lost = |why: &str| Next::End(Ended::Lost(why.to_owned()));
    let text = match frame {
        Some(Ok(WsMessage::Text(text))) => text,
        Some(Ok(WsMessage::Close(close))) => {
            let code = close.map(|close| u16::from(close.code));
            return Next::End(closed(code, session));
        }
        Some(Ok(_)) => return Next::Nothing,
        Some(Err(error)) => return lost(&error.to_string()),
        None => return lost("it closed the connection"),
    };
    let Ok(frame) = serde_json::from_str::<Frame>(&text) else {
        return lost("it sent something Rho can't read");
    };
    match frame.op {
        0 => {
            let kind = frame.t.unwrap_or_default();
            if let (Some(session), Some(seq)) = (session.as_mut(), frame.s) {
                session.seq = seq;
            }
            if kind == "READY" {
                let Some(ready) = parse::<Ready>(frame.d) else {
                    return lost("it signed the bot in without a session");
                };
                // One that names another host isn't resumed.
                *session = api
                    .hosts
                    .gateway(&ready.resume_gateway_url)
                    .map(|url| Session {
                        id: ready.session_id,
                        url,
                        seq: frame.s.unwrap_or_default(),
                    });
                hear(Event::Ready);
            } else if let Some(event) = event(&kind, frame.d) {
                hear(event);
            }
            Next::Nothing
        }
        1 => Next::Beat,
        7 => lost("Discord asked to connect again"),
        9 => {
            if frame.d != Value::Bool(true) {
                *session = None;
            }
            lost("the session ended")
        }
        11 => Next::Acked,
        _ => Next::Nothing,
    }
}

/// What a close with `code` means, by Discord's list of them.
fn closed(code: Option<u16>, session: &mut Option<Session>) -> Ended {
    let code = match code {
        Some(4004) => return Ended::Refused(BAD_TOKEN.to_owned()),
        Some(code @ 4010..=4013) => {
            return Ended::Refused(format!(
                "Discord no longer serves this version of Rho (code {code})"
            ))
        }
        // `add` turned it on; someone turned it off since.
        Some(4014) => {
            return Ended::Lost(
                "its app may not read messages; turn on Message Content Intent on its Bot page"
                    .to_owned(),
            )
        }
        Some(code) => code,
        None => return Ended::Lost("Discord closed the connection".to_owned()),
    };
    // These end the session too.
    if matches!(code, 4007 | 4009) {
        *session = None;
    }
    Ended::Lost(format!("Discord closed the connection (code {code})"))
}

/// The event of `kind` that brought `data`; `None` for one the bot doesn't
/// follow, edits among them.
fn event(kind: &str, data: Value) -> Option<Event> {
    let id = |name: &str| data.get(name)?.as_str()?.parse::<u64>().ok();
    match kind {
        "RESUMED" => Some(Event::Resumed),
        "MESSAGE_CREATE" => Some(Event::Message {
            channel: ChannelId(id("channel_id")?),
            message: Incoming(data),
        }),
        "GUILD_CREATE" => parse(data).map(Event::Server),
        // One in an outage comes back by itself.
        "GUILD_DELETE" if data.get("unavailable") != Some(&Value::Bool(true)) => {
            id("id").map(|server| Event::ServerGone(ServerId(server)))
        }
        "CHANNEL_CREATE"
        | "CHANNEL_UPDATE"
        | "CHANNEL_DELETE"
        | "GUILD_ROLE_UPDATE"
        | "GUILD_ROLE_DELETE"
        | "GUILD_MEMBER_UPDATE" => {
            id("guild_id").map(|server| Event::ServerChanged(ServerId(server)))
        }
        "THREAD_DELETE" => id("id").map(|id| Event::ThreadGone(ChannelId(id))),
        "THREAD_CREATE" | "THREAD_UPDATE" => parse(data).map(|thread| Event::Threads(vec![thread])),
        "THREAD_LIST_SYNC" => parse(data).map(|threads: Threads| Event::Threads(threads.threads)),
        _ => None,
    }
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
