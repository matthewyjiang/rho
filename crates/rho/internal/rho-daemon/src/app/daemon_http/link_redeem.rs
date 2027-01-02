//! `POST /link` and `POST /link/finish`: another machine redeems a link
//! code `rho/mesh/link_code` minted, then finishes the link with the token
//! it was handed (`crate::app::mesh::link` has the exchange).
//!
//! `POST /link` is served without a token, as `POST /pair` is, under the
//! same guards: a machine whose rho speaks another protocol is refused (`426`) before its
//! code is taken; the code dies on its first use, whatever follows; a code
//! minted for a device is refused, and so is one minted for another
//! machine a linked machine vouched for; the store work shares the redeems'
//! limit and drain; refusals are logged with the peer's address, never a
//! secret. A machine already linked is refused (`409`): a daemon's id is
//! no secret, so whoever holds a code must not take over another's link.
//! `POST /link/finish` takes the token `POST /link` handed out as its
//! bearer, which only the machine that redeemed the code holds, and
//! finishes a link once.

use std::net::SocketAddr;

use hyper::{Request, Response, StatusCode};
use rho_protocol::{
    BridgeToken, BridgeUrl, DaemonIdentity, PairingCode, ProtocolVersion, PROTOCOL_VERSION,
};

use super::{
    device_pair::host_name,
    pairing_codes::{CodeRefused, PairingCodeSet},
    redeem::{json_answer, no_store, Redeemer},
    server::refusal,
    tokens::unix_now,
};
use crate::app::{
    http_connection::Body,
    http_guard::bearer_token,
    mesh::{
        identity,
        link::{
            mint_token, older_of, report, reported_grant, LinkFailed, LinkFinishRequest,
            LinkRequest, LinkResponse, PROTOCOL_HEADER,
        },
        store::{DialToken, Finish, LinkSet},
    },
};

/// Why a link code linked nothing.
enum LinkRefused {
    /// The code is not one to link with now.
    Code(CodeRefused),
    /// The two machines' rhos speak different protocols: which to update.
    Outdated(LinkFailed),
    /// The request is not one to link with: why.
    Invalid(String),
    /// The machine is linked already: why, for it.
    Linked(String),
    /// Reading or saving the store, or the daemon's identity, failed.
    Failed(anyhow::Error),
}

/// Takes link `code` from the codes in `redeemer`'s accounts at `now`, then
/// records the link of `machine`, the redeemer, which reaches this bridge
/// with a fresh token: what each `POST /link` runs off the async workers.
fn redeem_link(
    redeemer_accounts: &crate::app::mcp_server::token_store::Accounts,
    state_dir: &std::path::Path,
    code: &PairingCode,
    (machine, protocol): (DaemonIdentity, Option<ProtocolVersion>),
    now: u64,
) -> Result<LinkResponse, LinkRefused> {
    let this = identity::load(state_dir, host_name)
        .map_err(LinkRefused::Failed)?
        .ok_or_else(|| {
            LinkRefused::Failed(anyhow::anyhow!(
                "the daemon has not made its identity on this rho home yet; start it"
            ))
        })?;
    if let Some(older) = older_of(&this.name, &machine.name, protocol) {
        return Err(LinkRefused::Outdated(LinkFailed::outdated(older)));
    }
    redeemer_accounts
        .update(|codes: &mut PairingCodeSet| Ok(codes.take_link(code, &machine.id, now)))
        .map_err(LinkRefused::Failed)?
        .map_err(LinkRefused::Code)?;
    if machine.id == this.id {
        return Err(LinkRefused::Invalid(
            "a machine cannot link with itself".to_owned(),
        ));
    }
    let token = mint_token().map_err(LinkRefused::Failed)?;
    let link = redeemer_accounts
        .update(|links: &mut LinkSet| Ok(links.redeemed(machine, &token, now)))
        .map_err(LinkRefused::Failed)?
        .map_err(|already| {
            LinkRefused::Linked(format!(
                "{} still lists this machine as {:?}; run `rho machines unlink {}` there, then link with a new code",
                this.name, already.name, shell_words::quote(&already.name)
            ))
        })?;
    Ok(LinkResponse {
        machine: this,
        token: token.secret().to_owned(),
        grant: report(&link.may_here),
        protocol: Some(PROTOCOL_VERSION),
    })
}

impl Redeemer {
    /// Answers `POST /link` from `peer`, whose `Host` and `Origin` passed.
    pub(super) async fn serve_link<B>(
        &self,
        request: Request<B>,
        peer: SocketAddr,
    ) -> Response<Body>
    where
        B: hyper::body::Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let link: LinkRequest = match self
            .read_json(request, peer, "the link is not {code, machine}")
            .await
        {
            Ok(link) => link,
            Err(response) => return *response,
        };
        let code = match link.code.parse::<PairingCode>() {
            Ok(code) => code,
            Err(error) => {
                return self.link_refused(peer, StatusCode::BAD_REQUEST, &error.to_string())
            }
        };
        let held = match self.begin(peer) {
            Ok(held) => held,
            Err(response) => return *response,
        };
        let machine = link.machine;
        let named = format!("{:?} ({})", machine.name, machine.id);
        let redeemed = tokio::task::spawn_blocking({
            let (accounts, state_dir) = (self.accounts.clone(), self.state_dir.clone());
            move || {
                let _held = held;
                redeem_link(
                    &accounts,
                    &state_dir,
                    &code,
                    (machine, link.protocol),
                    unix_now(),
                )
            }
        })
        .await
        .unwrap_or_else(|error| Err(LinkRefused::Failed(error.into())));
        match redeemed {
            Ok(answer) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_http::link_redeem", "linked machine {named} from {peer}");
                json_answer(&answer)
            }
            Err(LinkRefused::Code(CodeRefused::Expired)) => self.link_refused(
                peer,
                StatusCode::GONE,
                "the link code expired; run `rho machines link` again for a new one",
            ),
            Err(LinkRefused::Code(why)) => self.code_refused(peer, why),
            Err(LinkRefused::Outdated(why)) => {
                let mut refused =
                    self.link_refused(peer, StatusCode::UPGRADE_REQUIRED, &why.to_string());
                let protocol = serde_json::to_string(&PROTOCOL_VERSION)
                    .expect("a protocol version encodes")
                    .parse()
                    .expect("its JSON is a header value");
                refused.headers_mut().insert(PROTOCOL_HEADER, protocol);
                refused
            }
            Err(LinkRefused::Invalid(why)) => {
                self.link_refused(peer, StatusCode::BAD_REQUEST, &why)
            }
            Err(LinkRefused::Linked(why)) => self.link_refused(peer, StatusCode::CONFLICT, &why),
            Err(LinkRefused::Failed(error)) => self.failed(peer, "link a machine", &error),
        }
    }

    /// Answers `POST /link/finish` from `peer`, whose `Host` and `Origin`
    /// passed.
    pub(super) async fn serve_link_finish<B>(
        &self,
        request: Request<B>,
        peer: SocketAddr,
    ) -> Response<Body>
    where
        B: hyper::body::Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        // A bearer that is no token reaches no store, as a code that does
        // not parse doesn't at `POST /pair`.
        let Some(presented) =
            bearer_token(&request).filter(|presented| presented.parse::<BridgeToken>().is_ok())
        else {
            return self.link_refused(
                peer,
                StatusCode::UNAUTHORIZED,
                "missing or malformed bearer token",
            );
        };
        let finish: LinkFinishRequest = match self
            .read_json(
                request,
                peer,
                "the link's finish is not {token, url, grant}",
            )
            .await
        {
            Ok(finish) => finish,
            Err(response) => return *response,
        };
        let Ok(dial_token) = finish.token.parse::<BridgeToken>() else {
            return self.link_refused(
                peer,
                StatusCode::BAD_REQUEST,
                "the link's token is not rho_daemon_ and 64 hex digits",
            );
        };
        let url = match finish
            .url
            .as_deref()
            .map(str::parse::<BridgeUrl>)
            .transpose()
        {
            Ok(url) => url.map(|url| url.to_string()),
            Err(error) => {
                return self.link_refused(peer, StatusCode::BAD_REQUEST, &error.to_string())
            }
        };
        let finish = Finish {
            dial_token: DialToken::from(&dial_token),
            url,
            may_there: reported_grant(finish.grant),
        };
        let held = match self.begin(peer) {
            Ok(held) => held,
            Err(response) => return *response,
        };
        let finished = tokio::task::spawn_blocking({
            let accounts = self.accounts.clone();
            move || {
                let _held = held;
                accounts.update(|links: &mut LinkSet| {
                    Ok(links.finished(&presented, finish, unix_now()))
                })
            }
        })
        .await
        .unwrap_or_else(|error| Err(error.into()));
        match finished {
            Ok(Some(link)) => {
                tracing::info!(target: "rho_coding_agent::app::daemon_http::link_redeem", "finished the link of machine {:?} ({}) from {peer}", link.name, link.peer.id);
                json_answer(&serde_json::json!({}))
            }
            Ok(None) => self.link_refused(
                peer,
                StatusCode::UNAUTHORIZED,
                "no machine with a link to finish holds that token",
            ),
            Err(error) => self.failed(peer, "finish a link", &error),
        }
    }

    /// The answer to a link `peer` sent that was refused with `status`, for
    /// `reason`.
    fn link_refused(&self, peer: SocketAddr, status: StatusCode, reason: &str) -> Response<Body> {
        self.refused(peer, reason);
        no_store(refusal(status, reason))
    }
}
