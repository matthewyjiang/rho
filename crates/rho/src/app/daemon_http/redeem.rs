//! `POST /pair`: a new device redeems the one-time code `rho/device/pair`
//! minted ([`PairingCodeSet`]) for a bridge token of its own. It has no
//! token yet, so the bridge serves it without one, after the same `Host`
//! and `Origin` checks as `GET /ws`, as it serves another machine's link
//! (`super::link_redeem`), which shares the [`Redeemer`]'s guards.
//!
//! The code dies on its first use, whatever the answer: it is taken from
//! the store, and that saved, before the device's token is minted. Being
//! 128 random bits, it needs no limit on attempts. Anyone who reaches the
//! bridge can still ask, so a request reaches the store only once its code
//! parses, the store is written only when the code matched or an expired
//! one was pruned, at most [`MAX_REDEEMS`] redeems run at once, and
//! refusals are logged with the peer's address, never the code, as
//! the [`RefusalLog`] allows. The answer carries the token, so it is marked
//! `Cache-Control: no-store` and never logged.

use std::{net::SocketAddr, path::Path, sync::Arc};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{header, Method, Request, Response, StatusCode};
use rho_protocol::{DeviceClientId, PairRequest, PairResponse, PairingCode};
use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;

use super::{
    device_origins::{DeviceOrigins, Origin, Vouch},
    pairing_codes::{CodeRefused, DeviceName, PairingCodeSet, TakenCode},
    server::refusal,
    tokens::{unix_now, DaemonTokenSet},
};
use crate::app::{
    http_connection::Body,
    http_guard::{sha256_hex, NAME_MAX},
    http_refusal_log::RefusalLog,
    http_upgrade::InFlight,
    mcp_server::token_store::Accounts,
    mesh::{store::LinkSet, vouch as vouch_setting},
    server_log::ServerLog,
};

/// The path a device redeems its code at, beside [`super::server::ENDPOINT`].
pub(super) const PAIR_ENDPOINT: &str = "/pair";

/// The most a redeem's body may hold: a code, a name and a platform.
const MAX_BODY_BYTES: usize = 4 * 1024;

/// The most redeems the bridge runs at once; one past it is refused with
/// `503`, naming the limit, rather than queued.
//
// A person pairs one device at a time, a household perhaps a few at once;
// 8 leaves room past that and still trips on a flood. Redeems share the
// codes' lock and tokio's blocking threads with every `/ws` token check.
// Measured with the file store (one Linux machine, 24 cores): a good
// redeem took 1.17 ms (p50, p99 1.36 ms; 300 redeems) and an unknown code
// 27 µs, so 8 queue for about 10 ms at most. 2000 redeems at once without
// a limit slowed the token check from 0.46 ms to 38 ms (p90); at 8, the
// check stayed at 0.46 ms and the 1953 refused were answered in 133 ms.
const MAX_REDEEMS: usize = 8;

/// The longest platform kept, such as `ios`.
const PLATFORM_MAX: usize = 32;

/// What a device that names itself is called when its name keeps nothing.
const FALLBACK_NAME: &str = "device";

/// Why a code paired no device.
#[derive(Debug)]
enum RedeemRefused {
    /// The code is not one to redeem now.
    Code(CodeRefused),
    /// The code was minted for a vouched device this redeem may not pair.
    Vouch(VouchNotTaken),
    /// Reading or saving the codes, the tokens or the origins failed.
    Failed(anyhow::Error),
}

/// Why a code minted for a vouched device pairs none: the code is spent
/// either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
enum VouchNotTaken {
    /// It was vouched for one client, and another presented it, or one
    /// that sent no id.
    #[error(
        "a linked machine vouched for another client with this code; ask it to vouch for this one"
    )]
    ForAnotherClient,
    /// Since it was minted, this machine stopped taking the vouching
    /// machine's vouches: its setting is off, its grant to that machine
    /// lowered, or the two unlinked.
    #[error("this machine no longer takes devices that linked machine vouches for; pair the device directly here")]
    Withdrawn,
    /// Its vouch was forgotten since, as when the client was revoked
    /// everywhere.
    #[error("the linked machine's vouch for this code was taken back, as when the device was revoked everywhere; pair the device again")]
    Forgotten,
}

/// What the requests served without a device's token share (`POST /pair`,
/// `POST /link`, `POST /link/finish`): the accounts codes, tokens and links
/// are kept in, the redeems under way, and the refusals logged.
pub(super) struct Redeemer {
    pub(super) log: ServerLog,
    pub(super) accounts: Accounts,
    /// The daemon's state directory, where its identity is, which a link
    /// answers.
    pub(super) state_dir: std::path::PathBuf,
    /// At most [`MAX_REDEEMS`] permits, one held by each redeem.
    under_way: Arc<Semaphore>,
    /// The server's calls under way, which a stop or an upgrade waits for:
    /// each redeem counts in them until its store work is done, beside its
    /// connection, which counts until the answer is written.
    calls: InFlight,
    refusals: RefusalLog,
    /// Redeems the store failed, each logged as a refusal would be.
    failures: RefusalLog,
}

/// What a device sends with its code: what it calls itself, what it runs,
/// and its client's id.
struct Pairing {
    device_name: String,
    platform: Option<String>,
    client_id: Option<DeviceClientId>,
}

/// Takes `code` from the codes in `accounts` at `now`, saving them only
/// when that changed them, then gives the device `pairing` describes a
/// token, and records where it came from: what each `POST /pair` runs, off
/// the async workers, holding its permit and its call.
///
/// The whole pairing is one change of the tokens, under their lock, with
/// the change of the origins inside it. So the device's origin is saved
/// before its token is, and no one finds the device paired without it;
/// two pairings, or a pairing and a revoke, never run between each other's
/// steps; and when either can't be saved, no token is, and the device is
/// told it did not pair.
fn redeem(
    accounts: &Accounts,
    state_dir: &Path,
    code: &PairingCode,
    pairing: Pairing,
    now: u64,
) -> Result<PairResponse, RedeemRefused> {
    let taken = accounts
        .update(|codes: &mut PairingCodeSet| Ok(codes.take(code, now)))
        .map_err(RedeemRefused::Failed)?
        .map_err(RedeemRefused::Code)?;
    accounts
        .update(|tokens: &mut DaemonTokenSet| {
            accounts.update(|origins: &mut DeviceOrigins| {
                let vouch = origins.take_vouch(code, now);
                let admitted = admit(accounts, state_dir, taken, vouch, pairing.client_id)?;
                let (name, origin) = match admitted {
                    Ok(admitted) => admitted,
                    // The vouch is spent as the code is; no token changed.
                    Err(why) => return Ok(Err(why)),
                };
                // Before the token is minted: a device this one replaces
                // keeps its origin while its token is still the saved one.
                origins.prune(tokens);
                let paired = pair_device(tokens, name, &pairing.device_name, pairing.platform)?;
                if let Some(origin) = origin {
                    origins.record(&paired.name, sha256_hex(&paired.token), origin, now);
                }
                Ok(Ok(paired))
            })
        })
        .map_err(RedeemRefused::Failed)?
        .map_err(RedeemRefused::Vouch)
}

/// How the device that sent `client_id` with a code `taken`, minted with
/// `vouch` if a linked machine vouched for it, is named, and where it comes
/// from, if it says; or why the code does not pair it.
///
/// A code a linked machine vouched for pairs only the client it was
/// vouched for, and only while the daemon whose state is in `state_dir`
/// still takes that machine's vouches, as when it minted the code; its
/// device is recorded as vouched for by that machine.
fn admit(
    accounts: &Accounts,
    state_dir: &Path,
    taken: TakenCode,
    vouch: Option<Vouch>,
    client_id: Option<DeviceClientId>,
) -> anyhow::Result<Result<(DeviceName, Option<Origin>), VouchNotTaken>> {
    // A code minted vouched pairs nothing once its vouch is gone, never a
    // device paired directly. One an earlier rho saved again lost that it
    // was, but its vouch still says so.
    let name = match (taken, &vouch) {
        (TakenCode::Vouched, None) => return Ok(Err(VouchNotTaken::Forgotten)),
        (TakenCode::Vouched, Some(_)) => DeviceName::FromDevice,
        (TakenCode::Direct(name), _) => name,
    };
    let Some(vouch) = vouch else {
        return Ok(Ok((name, client_id.map(Origin::direct))));
    };
    if client_id.as_ref() != Some(&vouch.client_id) {
        return Ok(Err(VouchNotTaken::ForAnotherClient));
    }
    let links: LinkSet = accounts.load()?;
    let still = links.find(vouch.vouched_by.as_str()).is_ok_and(|link| {
        vouch_setting::admits(vouch_setting::accepted(state_dir), &link.may_here).is_ok()
    });
    if !still {
        return Ok(Err(VouchNotTaken::Withdrawn));
    }
    Ok(Ok((name, Some(Origin::from(vouch)))))
}

/// Mints the token of the device a code pairs, as `rho daemon token rotate`
/// mints one, recording when, and the `platform` the device said it runs.
/// A name the pairing chose is rotated, replacing the device that held it.
/// A device that names itself gets `device_name`, made a token name, with a
/// suffix when another device holds it.
fn pair_device(
    tokens: &mut DaemonTokenSet,
    name: DeviceName,
    device_name: &str,
    platform: Option<String>,
) -> anyhow::Result<PairResponse> {
    let name = match name {
        DeviceName::Chosen(name) => name,
        DeviceName::FromDevice => unclaimed(&token_name(device_name, FALLBACK_NAME), |name| {
            tokens.contains(name)
        }),
    };
    let token = tokens.rotate(&name)?;
    tokens.set_platform(&name, platform);
    Ok(PairResponse::new(token.secret(), name))
}

/// `device_name` as a token name: letters, digits, `-` and `_` kept, a run
/// of anything else between them made one `-`, and at most [`NAME_MAX`]
/// long; `fallback` when nothing is left. "Matthew's iPhone" is
/// `Matthews-iPhone`. A linked machine's name is made the same way.
pub(crate) fn token_name(device_name: &str, fallback: &str) -> String {
    let mut name = String::new();
    let mut gap = false;
    for character in device_name.chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            if gap && !name.is_empty() {
                name.push('-');
            }
            gap = false;
            name.push(character);
        } else if character == '-' || character.is_whitespace() || character == '.' {
            gap = true;
        }
        // Anything else, such as an apostrophe or an emoji, is dropped
        // without parting the words around it.
    }
    name.truncate(NAME_MAX);
    let name = name.trim_end_matches('-');
    if name.is_empty() {
        fallback.to_owned()
    } else {
        name.to_owned()
    }
}

/// `base`, or, when it is `taken`, the first of `base-2`, `base-3`, … not
/// taken, shortened to stay within [`NAME_MAX`].
pub(crate) fn unclaimed(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    (2_u32..)
        .map(|number| {
            let suffix = format!("-{number}");
            let stem = &base[..base.len().min(NAME_MAX - suffix.len())];
            format!("{stem}{suffix}")
        })
        .find(|name| !taken(name))
        .expect("some suffix is free")
}

/// What a device says it runs, kept to [`PLATFORM_MAX`] ASCII letters,
/// digits, `-`, `_` and `.`, for its token's record and the log; `None`
/// when nothing is left.
fn platform(raw: Option<&str>) -> Option<String> {
    let platform: String = raw?
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
        .take(PLATFORM_MAX)
        .collect();
    (!platform.is_empty()).then_some(platform)
}

impl Redeemer {
    /// Redeems codes kept in `accounts`, counting each redeem in `calls`,
    /// for the daemon whose state is in `state_dir`.
    pub(super) fn new(
        log: ServerLog,
        accounts: Accounts,
        calls: InFlight,
        state_dir: std::path::PathBuf,
    ) -> Self {
        Self {
            log,
            accounts,
            state_dir,
            under_way: Arc::new(Semaphore::new(MAX_REDEEMS)),
            calls,
            refusals: RefusalLog::new(log, "refused pairings"),
            failures: RefusalLog::new(log, "pairings that failed"),
        }
    }

    /// Logs that a pairing from `peer` was refused for `reason`, as the
    /// [`RefusalLog`] allows.
    pub(super) fn refused(&self, peer: SocketAddr, reason: &str) {
        self.refusals
            .log(format_args!("refused a pairing from {peer}: {reason}"));
    }

    /// Answers `POST /pair` from `peer`, whose `Host` and `Origin` passed.
    pub(super) async fn serve<B>(&self, request: Request<B>, peer: SocketAddr) -> Response<Body>
    where
        B: hyper::body::Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let refused = |status: StatusCode, reason: &str| {
            self.refused(peer, reason);
            no_store(refusal(status, reason))
        };
        let pair: PairRequest = match self
            .read_json(
                request,
                peer,
                "the pairing is not {code, device_name, platform, client_id}",
            )
            .await
        {
            Ok(pair) => pair,
            Err(response) => return *response,
        };
        // Before the store: a code that cannot be one this machine issued
        // takes no lock and reads nothing.
        let code = match pair.code.parse::<PairingCode>() {
            Ok(code) => code,
            Err(error) => return refused(StatusCode::BAD_REQUEST, &error.to_string()),
        };
        let held = match self.begin(peer) {
            Ok(held) => held,
            Err(response) => return *response,
        };
        let platform = platform(pair.platform.as_deref());
        let device_name = pair.device_name;
        let redeemed = tokio::task::spawn_blocking({
            let accounts = self.accounts.clone();
            let state_dir = self.state_dir.clone();
            let pairing = Pairing {
                device_name: device_name.clone(),
                platform: platform.clone(),
                client_id: pair.client_id,
            };
            move || {
                let _held = held;
                redeem(&accounts, &state_dir, &code, pairing, unix_now())
            }
        })
        .await
        .unwrap_or_else(|error| Err(RedeemRefused::Failed(error.into())));
        match redeemed {
            Ok(paired) => {
                self.log.info(format_args!(
                    "paired device {:?} ({device_name:?}, platform {platform:?}) from {peer}",
                    paired.name
                ));
                json_answer(&paired)
            }
            Err(RedeemRefused::Code(why)) => self.code_refused(peer, why),
            Err(RedeemRefused::Vouch(why)) => {
                let reason = why.to_string();
                self.refused(peer, &reason);
                no_store(refusal(StatusCode::FORBIDDEN, &reason))
            }
            Err(RedeemRefused::Failed(error)) => self.failed(peer, "pair a device", &error),
        }
    }

    /// Reads `request`'s body, JSON of `T`, from `peer`, or answers why
    /// not, saying the body is not `shape`: what each request the bridge
    /// serves without a WebSocket reads first.
    pub(super) async fn read_json<B, T: DeserializeOwned>(
        &self,
        request: Request<B>,
        peer: SocketAddr,
        shape: &str,
    ) -> Result<T, Box<Response<Body>>>
    where
        B: hyper::body::Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let refused = |status: StatusCode, reason: &str| {
            self.refused(peer, reason);
            Box::new(no_store(refusal(status, reason)))
        };
        if request.method() != Method::POST {
            let mut response = refused(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            response
                .headers_mut()
                .insert(header::ALLOW, header::HeaderValue::from_static("POST"));
            return Err(response);
        }
        if !is_json(&request) {
            return Err(refused(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "send the body as application/json",
            ));
        }
        let Ok(body) = Limited::new(request.into_body(), MAX_BODY_BYTES)
            .collect()
            .await
        else {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "the body could not be read, or is over 4 KiB",
            ));
        };
        serde_json::from_slice::<T>(&body.to_bytes())
            .map_err(|_| refused(StatusCode::BAD_REQUEST, shape))
    }

    /// What one request's store work holds while it runs, or the answer
    /// that [`MAX_REDEEMS`] already run: the permit, so the limit bounds
    /// the store work under way, and the call, so a stop or an upgrade
    /// waits for it rather than ending the process between taking a code
    /// and saving what it gives. Both are held by the work itself, which
    /// runs to its end even when the client hangs up.
    pub(super) fn begin(
        &self,
        peer: SocketAddr,
    ) -> Result<impl Send + 'static, Box<Response<Body>>> {
        let Ok(permit) = Arc::clone(&self.under_way).try_acquire_owned() else {
            let reason = format!(
                "the bridge is already redeeming MAX_REDEEMS ({MAX_REDEEMS}) pairing or link codes; try again"
            );
            self.refused(peer, &reason);
            let mut response = no_store(refusal(StatusCode::SERVICE_UNAVAILABLE, &reason));
            // The redeems under way end within about 10 ms (MAX_REDEEMS),
            // so the shortest wait the header can say is plenty.
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
            return Err(Box::new(response));
        };
        Ok((permit, self.calls.enter()))
    }

    /// The answer to a code `peer` presented that was refused for `why`.
    pub(super) fn code_refused(&self, peer: SocketAddr, why: CodeRefused) -> Response<Body> {
        let status = match why {
            CodeRefused::Unknown
            | CodeRefused::ForLink
            | CodeRefused::ForDevice
            | CodeRefused::ForAnotherMachine => StatusCode::FORBIDDEN,
            CodeRefused::Expired => StatusCode::GONE,
        };
        let reason = why.to_string();
        self.refused(peer, &reason);
        no_store(refusal(status, &reason))
    }

    /// The answer to a request from `peer` the store failed, logged as a
    /// refusal would be, saying the bridge could not `what`.
    pub(super) fn failed(
        &self,
        peer: SocketAddr,
        what: &str,
        error: &anyhow::Error,
    ) -> Response<Body> {
        self.failures
            .log(format_args!("could not {what} from {peer}: {error:#}"));
        no_store(refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("could not {what}; the bridge's log says why"),
        ))
    }
}

/// A `200` answering `body` as JSON, which no cache may keep.
pub(super) fn json_answer(body: &impl serde::Serialize) -> Response<Body> {
    let body = serde_json::to_vec(body).expect("an answer encodes");
    let mut response = Response::new(Full::new(Bytes::from(body)).boxed());
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    no_store(response)
}

/// Whether `request` says its body is JSON. Requiring it keeps a browser
/// from sending one without asking first, as a form cannot.
fn is_json<B>(request: &Request<B>) -> bool {
    request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
}

/// `response`, which no cache may keep.
pub(super) fn no_store(mut response: Response<Body>) -> Response<Body> {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
#[path = "redeem_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "redeem_steps_tests.rs"]
mod steps_tests;
