//! One daemon-local, operator-provisioned monitor. Account identities last
//! only for one refresh: a proxy can reuse a file's index for another login.

mod binding;
mod builtin;
mod reading;
mod reports;
mod retention;
mod setup;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::future::join_all;
use reqwest::{header::RETRY_AFTER, StatusCode};
use rho_protocol::{
    ErrorCode, LimitsFailure, LimitsOrigin, LimitsSample, LimitsSection, LimitsSectionId, RpcError,
    MAX_LINE_BYTES,
};
use tokio::time::{timeout_at, Instant};

use super::now_unix;
use crate::usage_limits_cache::Slot;
pub(crate) use binding::{forget, Snapshot};
use binding::{Activation, Connection};
use reading::{Account, Reading};
use reports::{notice, Report, Skipped, Target};
use retention::{Refresh, Retained};
pub(crate) use setup::{stale, Setup, Validated};

const LABEL: &str = "CLIProxyAPI (daemon)";
// One CP4 deadline for the whole pass, not one per account. Batches bound
// both simultaneous quota calls and work started before a throttle arrives.
const DEADLINE: Duration = Duration::from_secs(30);
const LANES: usize = 4;
// Use agy's report budget per account. Leave headroom below the RPC line
// ceiling for serialization, framing and operator-visible budget notices.
const QUOTA_BYTES: usize = 64 * 1024;
const WINDOW_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Audience {
    Local,
    Device,
}

#[derive(Default)]
pub(crate) struct Monitor {
    slot: Slot<Refresh>,
    last: Retained,
    throttle: Backoff,
    worker: Arc<tokio::sync::Mutex<()>>,
    marker: Arc<tokio::sync::Mutex<()>>,
}

type Backoff = Mutex<Option<(Activation, Instant, Duration)>>;

// These batch-wide outcomes must survive cancellation of the remaining lanes.
#[derive(Default)]
struct PassStatus {
    denied: bool,
    retry: Option<Duration>,
}

#[derive(Clone)]
enum Problem {
    Unsupported,
    Incomplete,
    Unavailable,
    Denied,
    Credential,
    Connection,
    Certificate,
    Redirect,
    Server,
    Plugin,
    Throttled(Duration),
    TimedOut,
    Size {
        budget: &'static str,
        limit: usize,
        observed: usize,
    },
}

impl Problem {
    fn note(&self, audience: Audience) -> String {
        match self {
            Self::Unsupported => "v8 quota unsupported".into(),
            Self::Incomplete => "incomplete account list".into(),
            Self::Throttled(_) => "rate limited".into(),
            Self::TimedOut => format!("refresh exceeded {} s", DEADLINE.as_secs()),
            Self::Size {
                budget,
                limit,
                observed,
            } => format!("{budget}: {observed} B > {limit} B"),
            _ if audience == Audience::Device => "unavailable".into(),
            Self::Denied => "access denied; check the management key and access rules".into(),
            Self::Credential => "could not read the saved monitoring credential".into(),
            Self::Certificate => {
                "certificate not trusted; check the hostname and daemon trust store".into()
            }
            Self::Connection => "connection failed; check the address and TLS trust".into(),
            Self::Redirect => "redirect refused; use the final management address".into(),
            Self::Server => "management request failed; check the service".into(),
            Self::Plugin => "quota request failed; check the plugin".into(),
            Self::Unavailable => "unavailable".into(),
        }
    }
}

impl Monitor {
    pub(super) async fn read(
        &self,
        audience: Audience,
        refresh: Option<LimitsSectionId>,
    ) -> Result<Option<LimitsSection>, RpcError> {
        let unknown = || RpcError::new(ErrorCode::InvalidParams, "unknown limits section");
        let deadline = Instant::now() + DEADLINE;
        let current = self.activation(audience, deadline).await;
        let active = match current {
            Ok(Some(active)) => active,
            Err(Problem::TimedOut) if audience == Audience::Device => {
                return Err(RpcError::new(
                    ErrorCode::InternalError,
                    Problem::TimedOut.note(audience),
                ));
            }
            _ if audience == Audience::Device => {
                return if refresh.is_some() {
                    Err(unknown())
                } else {
                    Ok(None)
                };
            }
            Ok(None) if refresh.is_none() => return Ok(None),
            Err(_) if refresh.is_some() => {
                return Err(RpcError::new(
                    ErrorCode::InternalError,
                    "could not read limits activation",
                ))
            }
            _ if refresh.is_some() => return Err(unknown()),
            _ => {
                let mut row = LimitsSection::new(
                    LimitsSectionId::new("monitor-unavailable".into()),
                    LABEL.into(),
                );
                row.failure = Some(LimitsFailure::Unavailable);
                return Ok(Some(row));
            }
        };
        let id = active.section_id();
        let mut row = LimitsSection::new(id, LABEL.into());
        row.refreshable = true;
        let Some(requested) = refresh else {
            self.last.publish(active, audience, &mut row);
            return Ok(Some(row));
        };
        if requested != row.id {
            return Err(unknown());
        }
        // Admission and publication belong to each caller. The shared pass
        // belongs to the monitor, even if the initiating device loses access.
        let result = self
            .slot
            .refresh(active.binding(), async {
                // Commit inside the shared pass. Waiters may finish their
                // authorization checks after a newer pass has already run.
                let result = self.refresh(active, deadline).await;
                self.last.complete(active, result)
            })
            .await;
        match self.activation(audience, deadline).await {
            Ok(current) if current != Some(active) => Ok(None),
            Err(problem) if audience == Audience::Device => Err(RpcError::new(
                ErrorCode::InternalError,
                problem.note(audience),
            )),
            Ok(_) => {
                result
                    .unwrap_or(Refresh::Busy)
                    .publish(&self.last, active, audience, &mut row);
                Ok(Some(row))
            }
            Err(Problem::TimedOut) => {
                let mut sample = LimitsSample::new(
                    LimitsOrigin::Live,
                    now_unix(),
                    vec![notice("Monitor".into(), Problem::TimedOut.note(audience))],
                );
                sample.partial = true;
                row.sample = Some(sample);
                Ok(Some(row))
            }
            _ => {
                row.failure = Some(LimitsFailure::Unavailable);
                Ok(Some(row))
            }
        }
    }

    async fn refresh(&self, active: Activation, deadline: Instant) -> Result<Reading, Problem> {
        if self
            .throttle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|(last, since, wait)| last == active && since.elapsed() < wait)
        {
            return Err(Problem::Throttled(DEADLINE));
        }
        let mut sample = Reading::new();
        let status = Mutex::new(PassStatus::default());
        let pass = self.collect(active, &mut sample, &status, deadline);
        let result = timeout_at(deadline, pass)
            .await
            .unwrap_or(Err(Problem::TimedOut));
        let status = status.into_inner().unwrap_or_else(|e| e.into_inner());
        if let Some(wait) = status.retry {
            sample.throttled = true;
            *self.throttle.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((active, Instant::now(), wait));
        }
        if status.denied {
            return Err(Problem::Denied);
        }
        if let Err(problem) = result {
            if let Problem::Throttled(wait) = problem {
                *self.throttle.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((active, Instant::now(), wait));
                if sample.accounts.is_empty() && sample.skipped == Skipped::default() {
                    return Err(problem);
                }
            }
            match problem {
                Problem::Throttled(_)
                | Problem::Size { .. }
                | Problem::Incomplete
                | Problem::TimedOut
                | Problem::Unsupported => sample.problem = Some(problem),
                Problem::Unavailable
                | Problem::Denied
                | Problem::Credential
                | Problem::Certificate
                | Problem::Connection
                | Problem::Redirect
                | Problem::Server
                | Problem::Plugin => return Err(problem),
            }
        }
        Ok(sample)
    }
    async fn activation(
        &self,
        audience: Audience,
        deadline: Instant,
    ) -> Result<Option<Activation>, Problem> {
        timeout_at(deadline, async {
            let permit = self.marker.clone().lock_owned().await;
            let (_permit, current) =
                tokio::task::spawn_blocking(move || (permit, Activation::current(audience)))
                    .await
                    .map_err(|_| Problem::Unavailable)?;
            if audience == Audience::Local {
                self.last
                    .invalidate_unless(current.as_ref().ok().copied().flatten());
            }
            current.map_err(|_| Problem::Unavailable)
        })
        .await
        .map_err(|_| Problem::TimedOut)?
    }

    // A timeout cannot cancel a keyring call or a blocking parser. Its worker
    // keeps the permit until it exits so later refreshes cannot pile up.
    async fn blocking<T: Send + 'static>(
        &self,
        run: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Problem> {
        let permit = self
            .worker
            .clone()
            .try_lock_owned()
            .map_err(|_| Problem::Unavailable)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            run()
        })
        .await
        .map_err(|_| Problem::Unavailable)
    }

    async fn collect(
        &self,
        active: Activation,
        sample: &mut Reading,
        status: &Mutex<PassStatus>,
        deadline: Instant,
    ) -> Result<(), Problem> {
        let connection = self
            .blocking(move || active.load())
            .await?
            .ok_or(Problem::Credential)?;
        let client = management_client()?;
        if self.activation(Audience::Local, deadline).await? != Some(active) {
            return Err(Problem::Unavailable);
        }
        let body = inventory(&client, &connection).await?;
        let accounts = self.blocking(move || reports::accounts(&body)).await??;
        sample.skipped = accounts.skipped;
        let mut bytes = 0;
        for batch in accounts.targets.chunks(LANES) {
            if self.activation(Audience::Local, deadline).await? != Some(active) {
                return Err(Problem::Unavailable);
            }
            if Instant::now() >= deadline {
                return Err(Problem::TimedOut);
            }
            let requests = batch.iter().map(|target| async {
                let fetch = quota(&client, &connection, target);
                timeout_at(deadline, fetch)
                    .await
                    .unwrap_or(Err(Problem::TimedOut))
                    .inspect_err(|problem| {
                        let mut status = status.lock().unwrap_or_else(|e| e.into_inner());
                        match problem {
                            Problem::Denied => {
                                self.last.invalidate_unless(None);
                                status.denied = true;
                            }
                            Problem::Throttled(wait) => {
                                status.retry = status.retry.max(Some(*wait))
                            }
                            _ => {}
                        }
                    })
            });
            let reports = join_all(requests).await;
            let status = status.lock().unwrap_or_else(|e| e.into_inner());
            if status.denied {
                return Err(Problem::Denied);
            }
            let mut expired = false;
            for (target, result) in batch.iter().zip(reports) {
                expired |= matches!(result, Err(Problem::TimedOut));
                let account = Account {
                    number: target.number,
                    provider: target.route.provider(),
                    report: result,
                };
                bytes += account.bytes()?;
                if bytes > WINDOW_BYTES {
                    return Err(Problem::Size {
                        budget: "windows",
                        limit: WINDOW_BYTES,
                        observed: bytes,
                    });
                }
                sample.accounts.push(account);
            }
            if status.retry.is_some() {
                break;
            }
            if expired {
                return Err(Problem::TimedOut);
            }
        }
        Ok(())
    }
}

fn management_client() -> Result<reqwest::Client, Problem> {
    rho_sessions::web_client::no_redirect_builder()
        .no_proxy()
        .build()
        .map_err(|_| Problem::Unavailable)
}

async fn inventory(client: &reqwest::Client, connection: &Connection) -> Result<Vec<u8>, Problem> {
    let list = client.get(format!("{}/credentials", connection.root));
    receive(list, connection, "inventory", MAX_LINE_BYTES).await
}

async fn quota(
    client: &reqwest::Client,
    connection: &Connection,
    target: &Target,
) -> Result<Report, Problem> {
    let id = match &target.route {
        reports::Route::Plugin { id, .. } => id,
        reports::Route::Builtin(route) => {
            return route
                .quota(client, connection, &target.index, target.number)
                .await
        }
    };
    let request = client
        .post(format!("{}/plugins/{id}/quota", connection.root))
        .json(&serde_json::json!({ "auth_index": target.index }));
    let body = receive(request, connection, "quota", QUOTA_BYTES)
        .await
        .map_err(|problem| match problem {
            Problem::Server => Problem::Plugin,
            other => other,
        })?;
    reports::report(target.number, &body)
}

async fn receive(
    request: reqwest::RequestBuilder,
    connection: &Connection,
    budget: &'static str,
    limit: usize,
) -> Result<Vec<u8>, Problem> {
    let mut response = request
        .bearer_auth(&connection.key)
        .send()
        .await
        .map_err(setup::connection_problem)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::TOO_MANY_REQUESTS => {
            return Err(Problem::Throttled(
                response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(retry_after)
                    .unwrap_or(DEADLINE),
            ))
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Problem::Denied),
        StatusCode::NOT_FOUND | StatusCode::NOT_IMPLEMENTED => return Err(Problem::Unsupported),
        status if status.is_redirection() => return Err(Problem::Redirect),
        _ => return Err(Problem::Server),
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Problem::Unavailable)? {
        let observed = body.len() + chunk.len();
        if observed > limit {
            return Err(Problem::Size {
                budget,
                limit,
                observed,
            });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn retry_after(text: &str) -> Option<Duration> {
    if let Ok(seconds) = text.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(text).ok()?;
    date.signed_duration_since(chrono::Utc::now()).to_std().ok()
}
