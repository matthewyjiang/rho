//! One daemon-local, operator-provisioned monitor. Account identities last
//! only for one refresh: a proxy can reuse a file's index for another login.

mod binding;
mod reports;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::future::join_all;
use reqwest::{header::RETRY_AFTER, Response, StatusCode};
use rho_protocol::{
    ErrorCode, LimitsFailure, LimitsOrigin, LimitsSample, LimitsSection, LimitsSectionId, RpcError,
    MAX_LINE_BYTES,
};
use tokio::time::{timeout_at, Instant};

use super::now_unix;
use crate::usage_limits_cache::Slot;
pub(crate) use binding::{forget, Setup};
use binding::{Activation, Connection};
use reports::{notice, Target};

const LABEL: &str = "CLIProxyAPI (daemon)";
// One CP4 deadline for the whole pass, not one per account. Batches bound
// both simultaneous plugin calls and work started before a throttle arrives.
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
    slot: Slot,
    throttle: Backoff,
    worker: Arc<tokio::sync::Mutex<()>>,
    marker: Arc<tokio::sync::Mutex<()>>,
}

type Backoff = Mutex<Option<(Activation, Instant, Duration)>>;

enum Problem {
    Unsupported,
    Incomplete,
    Unavailable,
    Denied,
    Throttled(Duration),
    TimedOut,
    Size {
        budget: &'static str,
        limit: usize,
        observed: usize,
    },
}

impl Problem {
    fn note(&self) -> String {
        match self {
            Self::Unsupported => "v8 plugin quota unsupported".into(),
            Self::Incomplete => "incomplete account list".into(),
            Self::Unavailable | Self::Denied => "unavailable".into(),
            Self::Throttled(_) => "rate limited".into(),
            Self::TimedOut => format!("refresh exceeded {} s", DEADLINE.as_secs()),
            Self::Size {
                budget,
                limit,
                observed,
            } => format!("{budget}: {observed} B > {limit} B"),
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
                    Problem::TimedOut.note(),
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
            return Ok(Some(row));
        };
        if requested != row.id {
            return Err(unknown());
        }
        // Admission and publication belong to each caller. The shared pass
        // belongs to the monitor, even if the initiating device loses access.
        let result = self
            .slot
            .refresh(
                active.binding(),
                self.refresh(active, row.clone(), deadline),
            )
            .await;
        match self.activation(audience, deadline).await {
            Ok(current) if current != Some(active) => Ok(None),
            Err(problem) if audience == Audience::Device => {
                Err(RpcError::new(ErrorCode::InternalError, problem.note()))
            }
            Ok(_) if result.is_ok() => Ok(result.ok().flatten()),
            Err(Problem::TimedOut) => {
                let mut sample = LimitsSample::new(
                    LimitsOrigin::Live,
                    now_unix(),
                    vec![notice("Monitor".into(), Problem::TimedOut.note())],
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

    async fn refresh(
        &self,
        active: Activation,
        mut row: LimitsSection,
        deadline: Instant,
    ) -> Option<LimitsSection> {
        if self
            .throttle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|(last, since, wait)| last == active && since.elapsed() < wait)
        {
            row.failure = Some(LimitsFailure::RateLimited);
            return Some(row);
        }
        let mut sample = LimitsSample::new(LimitsOrigin::Live, now_unix(), Vec::new());
        let pass = self.collect(active, &mut sample, deadline);
        if let Err(problem) = timeout_at(deadline, pass)
            .await
            .unwrap_or(Err(Problem::TimedOut))
        {
            if let Problem::Throttled(wait) = problem {
                *self.throttle.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((active, Instant::now(), wait));
                if sample.windows.is_empty() {
                    row.failure = Some(LimitsFailure::RateLimited);
                    return Some(row);
                }
            }
            if matches!(problem, Problem::Denied | Problem::Unavailable) {
                row.failure = Some(LimitsFailure::Unavailable);
                return Some(row);
            }
            sample.partial = true;
            sample
                .windows
                .push(notice("Monitor".into(), problem.note()));
        }
        row.sample = Some(sample);
        Some(row)
    }
    async fn activation(
        &self,
        audience: Audience,
        deadline: Instant,
    ) -> Result<Option<Activation>, Problem> {
        timeout_at(deadline, async {
            let permit = self.marker.clone().lock_owned().await;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                Activation::current(audience)
            })
            .await
            .map_err(|_| Problem::Unavailable)?
            .map_err(|_| Problem::Unavailable)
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
        sample: &mut LimitsSample,
        deadline: Instant,
    ) -> Result<(), Problem> {
        let connection = self
            .blocking(move || active.load())
            .await?
            .ok_or(Problem::Unavailable)?;
        let client = crate::web_client::no_redirect_builder()
            .no_proxy()
            .build()
            .map_err(|_| Problem::Unavailable)?;
        if self.activation(Audience::Local, deadline).await? != Some(active) {
            return Err(Problem::Unavailable);
        }
        let list = client.get(format!("{}/credentials", connection.root));
        let body = receive(list, &connection, "inventory", MAX_LINE_BYTES).await?;
        let accounts = self.blocking(move || reports::accounts(&body)).await??;
        if accounts.incomplete {
            sample.partial = true;
            sample.windows.push(notice(
                "Monitor".into(),
                "unsupported or ambiguous accounts".into(),
            ));
        }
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
            });
            let reports = join_all(requests).await;
            let retry = reports
                .iter()
                .filter_map(|report| match report {
                    Err(Problem::Throttled(wait)) => Some(*wait),
                    _ => None,
                })
                .max();
            if let Some(wait) = retry {
                *self.throttle.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((active, Instant::now(), wait));
            }
            let mut expired = false;
            for (target, result) in batch.iter().zip(reports) {
                let windows = match result {
                    Ok(report) => {
                        sample.partial |= report.partial;
                        report.windows
                    }
                    Err(Problem::Denied) => return Err(Problem::Denied),
                    Err(problem) => {
                        sample.partial = true;
                        expired |= matches!(problem, Problem::TimedOut);
                        vec![notice(format!("Account {}", target.number), problem.note())]
                    }
                };
                bytes += serde_json::to_vec(&windows)
                    .map_err(|_| Problem::Unavailable)?
                    .len();
                if bytes > WINDOW_BYTES {
                    return Err(Problem::Size {
                        budget: "windows",
                        limit: WINDOW_BYTES,
                        observed: bytes,
                    });
                }
                sample.windows.extend(windows);
            }
            if retry.is_some() {
                break;
            }
            if expired {
                return Err(Problem::TimedOut);
            }
        }
        Ok(())
    }
}

async fn quota(
    client: &reqwest::Client,
    connection: &Connection,
    target: &Target,
) -> Result<LimitsSample, Problem> {
    let request = client
        .post(format!(
            "{}/plugins/{}/quota",
            connection.root, target.plugin
        ))
        .json(&serde_json::json!({ "auth_index": target.index }));
    let body = receive(request, connection, "quota", QUOTA_BYTES).await?;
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
        .map_err(|_| Problem::Unavailable)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::TOO_MANY_REQUESTS => {
            return Err(Problem::Throttled(
                retry_after(&response).unwrap_or(DEADLINE),
            ))
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Problem::Denied),
        StatusCode::NOT_FOUND | StatusCode::NOT_IMPLEMENTED => return Err(Problem::Unsupported),
        _ => return Err(Problem::Unavailable),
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

fn retry_after(response: &Response) -> Option<Duration> {
    let text = response.headers().get(RETRY_AFTER)?.to_str().ok()?;
    if let Ok(seconds) = text.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(text).ok()?;
    date.signed_duration_since(chrono::Utc::now()).to_std().ok()
}
