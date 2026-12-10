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
//! Each side names the daemon features it links with ([`link_features`]):
//! each refuses a machine that does not name [`DaemonFeature::Mesh`], whose
//! rho is from before machines told each other how their sessions' turns
//! ended, so a person updates it first. A bridge from before linking answers
//! `POST /link` with `404`, which reads the same.
//!
//! Each answer that is not `200` is a short reason as text, as `POST /pair`
//! answers. A grant one side reports that the other's rho cannot read is
//! kept as not reported, never as a wider one. The redeemer follows no
//! redirect, reads at most [`MAX_ANSWER_BYTES`] of an answer, and waits for
//! each within a [`DialBudget`], so a bridge that took the connection and
//! went silent fails the link, saying so ([`Stalled`]).

use std::{fmt, time::Instant};

use anyhow::Context as _;
use reqwest::StatusCode;
use rho_protocol::{
    BridgeToken, BridgeUrl, CodePairing, DaemonFeature, DaemonId, DaemonIdentity, LinkGrant,
    PairingIntent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    dial_budget::{DialBudget, Stalled},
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
    /// The daemon features it links with ([`link_features`]); none from a
    /// rho before them.
    #[serde(default)]
    pub(crate) features: Vec<DaemonFeature>,
}

impl fmt::Debug for LinkRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LinkRequest")
            .field("code", &"..")
            .field("machine", &self.machine)
            .field("features", &self.features)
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
    /// The daemon features that bridge's machine links with
    /// ([`link_features`]); none from a rho before them.
    #[serde(default)]
    pub(crate) features: Vec<DaemonFeature>,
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

/// The daemon features this machine links with, which each side of a link
/// names to the other.
pub(crate) fn link_features() -> Vec<DaemonFeature> {
    vec![DaemonFeature::Mesh]
}

/// Whether a machine that named `features` can be linked with: it tells
/// this one how its sessions' turns end.
pub(crate) fn keeps_links(features: &[DaemonFeature]) -> bool {
    features.contains(&DaemonFeature::Mesh)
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
    /// The far side's rho, of the machine named so, can't link with this
    /// one: it does not name [`DaemonFeature::Mesh`].
    #[error("{0} runs a rho from before linked machines told each other how their sessions' turns end; update rho on {0}, then link again with a new string")]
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
        .parse::<rho_protocol::AnyPairing>()
        .map_err(|error| not(format!("{error}")))?;
    let code = match parsed {
        rho_protocol::AnyPairing::Code(code) => code,
        rho_protocol::AnyPairing::Token(token) => {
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
    let budget = DialBudget::of_this_process();
    let client = far_bridge_client(budget).map_err(LinkFailed::Here)?;
    let name = &pairing.name;
    let answered = post(
        &client,
        budget,
        &pairing.url.beside(LINK_ENDPOINT),
        /*bearer*/ None,
        &LinkRequest {
            code: pairing.code.secret().to_owned(),
            machine: redeeming.this.clone(),
            features: link_features(),
        },
    )
    .await
    .map_err(|refused| match refused {
        Refused::NotFound => LinkFailed::Outdated(plain(name)),
        refused => far(format!("{name}'s bridge at {}: {refused}", pairing.url)),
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
    if !keeps_links(&answer.features) {
        return Err(LinkFailed::Outdated(plain(name)));
    }
    let dial_token: BridgeToken = answer.token.parse().map_err(|_| {
        far(format!(
            "{name}'s bridge handed out a token this rho cannot use"
        ))
    })?;
    let its_token = mint_token().map_err(LinkFailed::Here)?;
    post(
        &client,
        budget,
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
    .map_err(|refused| {
        far(format!(
            "{name}'s bridge did not finish the link: {refused}; if linking again is refused, unlink this machine on {name} first"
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

/// Why a far bridge answered a post with no body to read.
#[derive(Debug, thiserror::Error)]
enum Refused {
    /// It has no such endpoint: its rho is from before linking.
    #[error("it does not link machines (404)")]
    NotFound,
    /// It took the connection, or not, and went silent.
    #[error(transparent)]
    Stalled(Stalled),
    #[error("{0}")]
    Why(String),
}

/// Posts `body` as JSON to `url` with `client`, built with `budget`, and
/// `bearer` if any: the answer's body on `200`, else why not.
async fn post(
    client: &reqwest::Client,
    budget: DialBudget,
    url: &str,
    bearer: Option<&BridgeToken>,
    body: &impl Serialize,
) -> Result<Vec<u8>, Refused> {
    let why = Refused::Why;
    let mut request = client.post(url).json(body);
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer.secret());
    }
    let started = Instant::now();
    let mut response = request.send().await.map_err(|error| {
        Stalled::of_request(&error, budget, started.elapsed()).map_or_else(
            || why(format!("could not reach it: {error}")),
            Refused::Stalled,
        )
    })?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Err(Refused::NotFound);
    }
    let body = read_capped(&mut response, ("MAX_ANSWER_BYTES", MAX_ANSWER_BYTES))
        .await
        .map_err(|error| why(format!("{error} ({status})")))?;
    if status.is_success() {
        Ok(body)
    } else {
        let reason = plain(String::from_utf8_lossy(&body).trim());
        Err(why(format!("it refused ({status}): {reason}")))
    }
}

/// An HTTP client for a far machine's bridge, waiting at most `budget`'s
/// connect to connect and its answer for an answer, connecting included,
/// which [`Stalled::of_request`] reads a timeout by.
pub(super) fn far_bridge_client(budget: DialBudget) -> anyhow::Result<reqwest::Client> {
    crate::reqwest_client_builder()
        // A bridge listens on a private or overlay address, which a proxy
        // for the internet cannot reach.
        .no_proxy()
        // What goes to a bridge, a code or a token, goes only to the
        // address this machine was given, never where it redirects.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(budget.connect)
        .timeout(budget.answer)
        .build()
        .context("could not make an HTTP client")
}

/// `response`'s body, read to its end unless it runs past `limit`, the
/// budget's name and bytes.
pub(super) async fn read_capped(
    response: &mut reqwest::Response,
    (name, limit): (&str, usize),
) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("its answer broke off: {error}"))?
    {
        if body.len() + chunk.len() > limit {
            return Err(format!("its answer ran past {name} ({limit})"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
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
