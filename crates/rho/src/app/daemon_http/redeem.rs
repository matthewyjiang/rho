//! `POST /pair`: a new device redeems the one-time code `rho/device/pair`
//! minted ([`PairingCodeSet`]) for a bridge token of its own. It has no
//! token yet, so this is the one request the bridge serves without one,
//! after the same `Host` and `Origin` checks as `GET /ws`.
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

use std::{net::SocketAddr, sync::Arc};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{header, Method, Request, Response, StatusCode};
use rho_protocol::{PairRequest, PairResponse, PairingCode};
use tokio::sync::Semaphore;

use super::{
    pairing_codes::{CodeRefused, DeviceName, PairingCodeSet},
    refusals::RefusalLog,
    server::{refusal, Body},
    tokens::{unix_now, DaemonTokenSet},
};
use crate::app::{http_upgrade::InFlight, mcp_server::token_store::Accounts};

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

/// The longest token name, as `rho daemon token` takes one.
const NAME_MAX: usize = 64;

/// The longest platform kept, such as `ios`.
const PLATFORM_MAX: usize = 32;

/// What a device that names itself is called when its name keeps nothing.
const FALLBACK_NAME: &str = "device";

/// Why a code paired no device.
#[derive(Debug)]
enum RedeemRefused {
    /// The code is not one to redeem now.
    Code(CodeRefused),
    /// Reading or saving the codes or the tokens failed.
    Failed(anyhow::Error),
}

/// What `POST /pair` shares across requests: the accounts codes and
/// tokens are kept in, the redeems under way, and the refusals logged.
pub(super) struct Redeemer {
    accounts: Accounts,
    /// At most [`MAX_REDEEMS`] permits, one held by each redeem.
    under_way: Arc<Semaphore>,
    /// The server's calls under way, which a stop or an upgrade waits for:
    /// each redeem counts in them until its store work is done.
    calls: InFlight,
    refusals: RefusalLog,
    /// Redeems the store failed, each logged as a refusal would be.
    failures: RefusalLog,
}

/// Takes `code` from the codes in `accounts` at `now`, saving them only
/// when that changed them, then gives the device it pairs a token: what
/// each `POST /pair` runs, off the async workers, holding its permit and
/// its call.
fn redeem(
    accounts: &Accounts,
    code: &PairingCode,
    device_name: &str,
    platform: Option<String>,
    now: u64,
) -> Result<PairResponse, RedeemRefused> {
    let name = accounts
        .update(|codes: &mut PairingCodeSet| Ok(codes.take(code, now)))
        .map_err(RedeemRefused::Failed)?
        .map_err(RedeemRefused::Code)?;
    accounts
        .update(|tokens: &mut DaemonTokenSet| pair_device(tokens, name, device_name, platform))
        .map_err(RedeemRefused::Failed)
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
        DeviceName::FromDevice => unclaimed(&token_name(device_name), tokens),
    };
    let token = tokens.rotate(&name)?;
    tokens.set_platform(&name, platform);
    Ok(PairResponse::new(token.secret(), name))
}

/// `device_name` as a token name: letters, digits, `-` and `_` kept, a run
/// of anything else between them made one `-`, and at most [`NAME_MAX`]
/// long; [`FALLBACK_NAME`] when nothing is left. "Matthew's iPhone" is
/// `Matthews-iPhone`.
fn token_name(device_name: &str) -> String {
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
        FALLBACK_NAME.to_owned()
    } else {
        name.to_owned()
    }
}

/// `base`, or, when a token holds it, the first of `base-2`, `base-3`, …
/// none holds, shortened to stay within [`NAME_MAX`].
fn unclaimed(base: &str, tokens: &DaemonTokenSet) -> String {
    if !tokens.contains(base) {
        return base.to_owned();
    }
    (2_u32..)
        .map(|number| {
            let suffix = format!("-{number}");
            let stem = &base[..base.len().min(NAME_MAX - suffix.len())];
            format!("{stem}{suffix}")
        })
        .find(|name| !tokens.contains(name))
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
    /// Redeems codes kept in `accounts`, counting each redeem in `calls`.
    pub(super) fn new(accounts: Accounts, calls: InFlight) -> Self {
        Self {
            accounts,
            under_way: Arc::new(Semaphore::new(MAX_REDEEMS)),
            calls,
            refusals: RefusalLog::new("refused pairings"),
            failures: RefusalLog::new("pairings that failed"),
        }
    }

    /// Logs that a pairing from `peer` was refused for `reason`, as the
    /// the [`RefusalLog`] allows.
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
        if request.method() != Method::POST {
            let mut response = refused(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            response
                .headers_mut()
                .insert(header::ALLOW, header::HeaderValue::from_static("POST"));
            return response;
        }
        if !is_json(&request) {
            return refused(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "send the pairing as application/json",
            );
        }
        let Ok(body) = Limited::new(request.into_body(), MAX_BODY_BYTES)
            .collect()
            .await
        else {
            return refused(
                StatusCode::BAD_REQUEST,
                "the pairing's body could not be read, or is over 4 KiB",
            );
        };
        let Ok(pair) = serde_json::from_slice::<PairRequest>(&body.to_bytes()) else {
            return refused(
                StatusCode::BAD_REQUEST,
                "the pairing is not {code, device_name, platform}",
            );
        };
        // Before the store: a code that cannot be one this machine issued
        // takes no lock and reads nothing.
        let code = match pair.code.parse::<PairingCode>() {
            Ok(code) => code,
            Err(error) => return refused(StatusCode::BAD_REQUEST, &error.to_string()),
        };
        // Both held by the redeem itself, which runs to its end even when
        // the device hangs up: the permit, so the limit bounds the store
        // work under way, and the call, so a stop or an upgrade waits for
        // it rather than ending the process between taking the code and
        // saving the device's token.
        let Ok(permit) = Arc::clone(&self.under_way).try_acquire_owned() else {
            let mut response = refused(
                StatusCode::SERVICE_UNAVAILABLE,
                &format!(
                    "the bridge is already redeeming MAX_REDEEMS ({MAX_REDEEMS}) pairing codes; try again"
                ),
            );
            // The redeems under way end within about 10 ms (MAX_REDEEMS),
            // so the shortest wait the header can say is plenty.
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
            return response;
        };
        let platform = platform(pair.platform.as_deref());
        let device_name = pair.device_name;
        let redeemed = tokio::task::spawn_blocking({
            let (accounts, device_name, platform) =
                (self.accounts.clone(), device_name.clone(), platform.clone());
            let call = self.calls.enter();
            move || {
                let _held = (permit, call);
                redeem(&accounts, &code, &device_name, platform, unix_now())
            }
        })
        .await
        .unwrap_or_else(|error| Err(RedeemRefused::Failed(error.into())));
        match redeemed {
            Ok(paired) => {
                eprintln!(
                    "rho daemon serve: paired device {:?} ({device_name:?}, platform {platform:?}) from {peer}",
                    paired.name
                );
                let body = serde_json::to_vec(&paired).expect("two strings encode");
                let mut response = Response::new(Full::new(Bytes::from(body)).boxed());
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    header::HeaderValue::from_static("application/json"),
                );
                no_store(response)
            }
            Err(RedeemRefused::Code(why @ CodeRefused::Unknown)) => {
                refused(StatusCode::FORBIDDEN, &why.to_string())
            }
            Err(RedeemRefused::Code(why @ CodeRefused::Expired)) => {
                refused(StatusCode::GONE, &why.to_string())
            }
            Err(RedeemRefused::Failed(error)) => {
                self.failures.log(format_args!(
                    "could not pair a device from {peer}: {error:#}"
                ));
                no_store(refusal(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not pair the device; the bridge's log says why",
                ))
            }
        }
    }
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
fn no_store(mut response: Response<Body>) -> Response<Body> {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
#[path = "redeem_tests.rs"]
mod tests;
