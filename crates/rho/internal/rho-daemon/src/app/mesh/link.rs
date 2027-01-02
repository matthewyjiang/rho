//! Linking two machines: what the machine that redeems a link code sends
//! the bridge of the machine that minted it, over plain HTTP beside its
//! WebSocket, and that redeemer's side of the exchange.
//!
//! It takes two requests, so the redeemer sends nothing of its own before
//! the far side has proven it is the daemon the pairing string names:
//!
//! 1. `POST /link` with the code and the redeemer's identity
//!    ([`LinkRequest`]). The bridge takes the code, refusing one minted for
//!    a device, mints the token the redeemer reaches it with, records the
//!    link, and answers its daemon's identity, that token, and what the
//!    redeemer may do there ([`LinkResponse`]). The redeemer checks the
//!    identity against the string's.
//! 2. `POST /link/finish`, authenticated with that token, with the token
//!    the redeemer minted for the other to reach it with, where the
//!    redeemer's own bridge is, if it has one, and what the other may do on
//!    the redeemer ([`LinkFinishRequest`]). The bridge records them on the
//!    link.
//!
//! Each side names the protocol it speaks, and refuses a machine whose
//! hello it would refuse, so a person updates the older one first
//! ([`older_of`]). A rho before 4.0 names none, and a bridge from before
//! linking answers `POST /link` with `404`, which read as older.
//!
//! Each answer that is not `200` is a short reason as text, as `POST /pair`
//! answers. A grant one side reports that the other's rho cannot read is
//! kept as not reported, never as a wider one. The redeemer follows no
//! redirect, reads at most [`MAX_ANSWER_BYTES`] of an answer, and waits for
//! each within a [`DialBudget`], so a bridge that took the connection and
//! went silent fails the link, saying so ([`Stalled`]).

use std::fmt;

use anyhow::Context as _;
use reqwest::StatusCode;
use rho_protocol::{
    BridgeToken, BridgeUrl, CodePairing, DaemonId, DaemonIdentity, LinkGrant, PairingIntent,
    ProtocolVersion, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    dial_budget::{Answer, DialBudget, FarBridge, Stalled, Unsent},
    store::{DialToken, Linked},
};
use crate::app::http_guard::new_secret;

/// The path of the first request, beside the bridge's WebSocket.
pub(crate) const LINK_ENDPOINT: &str = "/link";

/// The path of the second request.
pub(crate) const LINK_FINISH_ENDPOINT: &str = "/link/finish";

/// The most of an answer the redeemer reads.
//
// A tripwire for a far side that answers without end: a link's answer is
// two identities, a token and a grant, under 1 KiB without folders, and the
// bridge reads at most 4 KiB of a request (`daemon_http::redeem`), so
// 64 KiB holds any grant one could set there many times over.
const MAX_ANSWER_BYTES: usize = 64 * 1024;

/// The most of a refusal's reason, or of a name, the redeemer passes on
/// from the far side, in characters.
const MAX_REASON_CHARS: usize = 300;

/// The body of `POST /link`. `Debug` leaves the code out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LinkRequest {
    /// The link code, as [`rho_protocol::PairingCode::secret`] gives it.
    pub(crate) code: String,
    /// The machine that redeems it.
    pub(crate) machine: DaemonIdentity,
    /// The protocol it speaks; none from a rho before 4.0.
    #[serde(default)]
    pub(crate) protocol: Option<ProtocolVersion>,
}

impl fmt::Debug for LinkRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LinkRequest")
            .field("code", &"..")
            .field("machine", &self.machine)
            .field("protocol", &self.protocol)
            .finish()
    }
}

/// What `POST /link` answers with `200`.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct LinkResponse {
    /// The daemon whose bridge answered.
    pub(crate) machine: DaemonIdentity,
    /// The token the redeemer reaches that bridge with, shown only this
    /// once.
    pub(crate) token: String,
    /// What the redeemer may do there, a [`LinkGrant`], read as
    /// [`reported_grant`] reads it.
    #[serde(default)]
    pub(crate) grant: Value,
    /// The protocol that machine speaks; none from a rho before 4.0.
    #[serde(default)]
    pub(crate) protocol: Option<ProtocolVersion>,
}

/// The body of `POST /link/finish`, sent with the token `POST /link`
/// answered as its bearer. `Debug` leaves the token out.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct LinkFinishRequest {
    /// The token the other machine reaches the redeemer's bridge with.
    pub(crate) token: String,
    /// Where the redeemer's bridge is, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    /// What the other machine may do on the redeemer, as
    /// [`LinkResponse::grant`] is.
    #[serde(default)]
    pub(crate) grant: Value,
}

impl fmt::Debug for LinkFinishRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LinkFinishRequest")
            .field("token", &"..")
            .field("url", &self.url)
            .finish()
    }
}

/// Names the protocol a bridge speaks, as JSON, on its refusal (`426`) of a
/// machine that speaks another.
pub(crate) const PROTOCOL_HEADER: &str = "rho-protocol";

/// Which of this machine, named `this`, and `other`, which speaks
/// `protocol`, has the older rho, when the two can't keep a link.
pub(crate) fn older_of<'a>(
    this: &'a str,
    other: &'a str,
    protocol: Option<ProtocolVersion>,
) -> Option<&'a str> {
    match protocol {
        Some(protocol) if protocol.is_compatible_with(PROTOCOL_VERSION) => None,
        Some(protocol) if protocol > PROTOCOL_VERSION => Some(this),
        _ => Some(other),
    }
}

/// A grant the other machine reported, as this rho reads it: `None` for
/// one it cannot, such as a newer rho's with a narrowing field this one
/// does not know, which must never read as the wider grant without it.
pub(crate) fn reported_grant(grant: Value) -> Option<LinkGrant> {
    LinkGrant::from_value_strictly(grant).ok()
}

/// `grant`, as a report.
pub(crate) fn report(grant: &LinkGrant) -> Value {
    serde_json::to_value(grant).expect("a grant encodes")
}

/// A fresh token for a linked machine to reach this one's bridge with,
/// shaped as a device's is, so the bridge reads it the same way.
pub(crate) fn mint_token() -> anyhow::Result<BridgeToken> {
    new_secret(BridgeToken::PREFIX)
        .parse()
        .context("minted a link token the bridge would refuse")
}

/// What this machine sends the one it links with.
pub(crate) struct Redeeming {
    /// This machine.
    pub(crate) this: DaemonIdentity,
    /// Where this machine's bridge is, if it has one.
    pub(crate) url: Option<BridgeUrl>,
}

/// Why a link code linked nothing. Each says what happened, for the person
/// linking.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LinkFailed {
    /// The string is not one that links a machine.
    #[error("{0}")]
    NotALinkString(String),
    /// The far side could not be reached, refused, or answered wrongly.
    #[error("{0}")]
    FarSide(String),
    /// The two machines' rhos speak different protocols: which to update
    /// ([`Self::outdated`]), as either side found.
    #[error("{0}")]
    Outdated(String),
    /// This machine could not do its part.
    #[error(transparent)]
    Here(anyhow::Error),
}

/// The daemon a pairing string links with, from its code pairing, or why
/// the string links nothing.
pub(crate) fn link_target(pairing: &str) -> Result<(CodePairing, DaemonId), LinkFailed> {
    let not = |why: String| LinkFailed::NotALinkString(why);
    let parsed = pairing
        .parse::<rho_protocol::Pairing>()
        .map_err(|error| not(format!("{error}")))?;
    let code = match parsed {
        rho_protocol::Pairing::Code(code) => code,
        rho_protocol::Pairing::Token(token) => {
            return Err(not(format!(
                "that string connects an app to {}, not a machine; mint a link string on {}",
                token.name, token.name
            )))
        }
        _ => return Err(not("that string is not a link string".to_owned())),
    };
    match code.intent.clone() {
        PairingIntent::Link { machine, .. } => Ok((code, machine)),
        PairingIntent::Device => Err(not(format!(
            "that string pairs a device, not a machine; mint a link string on {}",
            code.name
        ))),
        _ => Err(not("that string is not a link string".to_owned())),
    }
}

impl LinkFailed {
    /// The machine named `older` has the older rho of the two.
    pub(crate) fn outdated(older: &str) -> Self {
        let older = plain(older);
        Self::Outdated(format!(
            "{older}'s rho is too old to link with the other machine; update rho on {older}, then link again with a new string"
        ))
    }
}

/// Redeems `pairing`'s link code, which links with the daemon `expected`,
/// at its bridge, as `redeeming` says: the link as this machine keeps it.
/// Nothing of this machine's is sent before the far side answered as
/// `expected`.
pub(crate) async fn redeem(
    pairing: &CodePairing,
    expected: &DaemonId,
    redeeming: Redeeming,
) -> Result<Linked, LinkFailed> {
    let far = |why: String| LinkFailed::FarSide(why);
    let bridge = FarBridge::new(DialBudget::of_this_process()).map_err(LinkFailed::Here)?;
    let name = &pairing.name;
    let answered = post(
        &bridge,
        Answer::First,
        &pairing.url.beside(LINK_ENDPOINT),
        /*bearer*/ None,
        &LinkRequest {
            code: pairing.code.secret().to_owned(),
            machine: redeeming.this.clone(),
            protocol: Some(PROTOCOL_VERSION),
        },
    )
    .await
    .map_err(|failed| match failed {
        PostFailed::NotFound => LinkFailed::outdated(name),
        PostFailed::Outdated(protocol) => LinkFailed::outdated(
            older_of(&redeeming.this.name, name, protocol).unwrap_or(name),
        ),
        PostFailed::Unreachable => far(format!("can't reach Rho on {name}; check that it's online and run `rho machines link` there again")),
        failed @ (PostFailed::Stalled(_) | PostFailed::Why(_)) => far(failed.to_string()),
    })?;
    let answer: LinkResponse = serde_json::from_slice(&answered).map_err(|_| {
        far(format!(
            "{name}'s bridge at {} answered something that is not a link",
            pairing.url
        ))
    })?;
    if answer.machine.id != *expected {
        return Err(far(format!(
            "the machine at {} is {} ({}), not the {name} ({expected}) the string names; nothing was sent to it",
            pairing.url,
            plain(&answer.machine.name),
            answer.machine.id
        )));
    }
    if let Some(older) = older_of(&redeeming.this.name, name, answer.protocol) {
        return Err(LinkFailed::outdated(older));
    }
    let dial_token: BridgeToken = answer.token.parse().map_err(|_| {
        far(format!(
            "{name}'s bridge handed out a token this rho cannot use"
        ))
    })?;
    let its_token = mint_token().map_err(LinkFailed::Here)?;
    post(
        &bridge,
        Answer::Next,
        &pairing.url.beside(LINK_FINISH_ENDPOINT),
        Some(&dial_token),
        &LinkFinishRequest {
            token: its_token.secret().to_owned(),
            url: redeeming.url.as_ref().map(ToString::to_string),
            // What a new link may do here, as this machine keeps it.
            grant: report(&LinkGrant::default()),
        },
    )
    .await
    .map_err(|failed| {
        far(format!(
            "{name}'s bridge did not finish the link: {failed}; if linking again is refused, unlink this machine on {name} first"
        ))
    })?;
    Ok(Linked {
        peer: answer.machine,
        url: pairing.url.to_string(),
        dial_token: DialToken::from(&dial_token),
        its_token,
        may_there: reported_grant(answer.grant),
    })
}

/// Why a post to a far bridge brought back no body to read.
#[derive(Debug, thiserror::Error)]
enum PostFailed {
    #[error("could not reach the other machine")]
    Unreachable,
    /// It has no such endpoint: its rho is from before linking.
    #[error("it does not link machines (404)")]
    NotFound,
    /// It speaks another protocol (`426`): which, if it says so. A rho
    /// before 4.0 doesn't, and its text takes this machine for the older.
    #[error("it speaks another protocol (426)")]
    Outdated(Option<ProtocolVersion>),
    /// A step of reaching it ran out of its part of the budget.
    #[error(transparent)]
    Stalled(Stalled),
    /// It could not be reached, or it refused: why.
    #[error("{0}")]
    Why(String),
}

/// Posts `body` as JSON to `url` on `bridge`, with `bearer` if any, its
/// answer being `answer` ([`FarBridge::send`]): the answer's body on
/// `200`, else why not.
async fn post(
    bridge: &FarBridge,
    answer: Answer,
    url: &str,
    bearer: Option<&BridgeToken>,
    body: &impl Serialize,
) -> Result<Vec<u8>, PostFailed> {
    let why = PostFailed::Why;
    let mut request = bridge.post(url).json(body);
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer.secret());
    }
    let mut response = bridge
        .send(request, answer)
        .await
        .map_err(|unsent| match unsent {
            Unsent::Stalled(stalled) => PostFailed::Stalled(stalled),
            Unsent::Failed(error) => {
                tracing::warn!(target: "rho_coding_agent::app::mesh::link", ?error, "could not send link request");
                PostFailed::Unreachable
            }
        })?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Err(PostFailed::NotFound);
    }
    if status == StatusCode::UPGRADE_REQUIRED {
        let protocol = response.headers().get(PROTOCOL_HEADER);
        return Err(PostFailed::Outdated(protocol.and_then(|protocol| {
            serde_json::from_slice(protocol.as_bytes()).ok()
        })));
    }
    let body = bridge
        .read_capped(&mut response, ("MAX_ANSWER_BYTES", MAX_ANSWER_BYTES))
        .await
        .map_err(|error| why(format!("{error} ({status})")))?;
    if status.is_success() {
        Ok(body)
    } else {
        let reason = plain(String::from_utf8_lossy(&body).trim());
        tracing::warn!(target: "rho_coding_agent::app::mesh::link", %status, "link request refused");
        Err(if reason.is_empty() {
            why("the other machine refused the link".to_owned())
        } else {
            why(reason)
        })
    }
}

/// Text the far side sent, kept short and on one line for a person to
/// read: at most [`MAX_REASON_CHARS`], each control character escaped.
fn plain(text: &str) -> String {
    text.chars()
        .take(MAX_REASON_CHARS)
        .flat_map(|character| {
            let escaped: Vec<char> = if character.is_control() {
                character.escape_default().collect()
            } else {
                vec![character]
            };
            escaped
        })
        .collect()
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
