//! One ordered source list for passive snapshots and independent live reads.

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
    time::Duration,
};

use rho_protocol::{
    ErrorCode, LimitsFailure, LimitsOrigin, LimitsReadResponse, LimitsSample, LimitsSection,
    LimitsSectionId, LimitsWindow, RpcError,
};
use sha2::{Digest, Sha256};

use super::{
    antigravity as agy, claude_probe as usage_probe, now_unix, CodexUsage, CredentialStore,
    LimitsLogin, OpenCodeGoUsage, ProviderLimits, ProviderUsageLimits, TokenAuthSource,
    TokenUsageSource, UsageProvider, UsageProviderKind, XaiUsage,
};
use crate::usage_limits_cache::{Binding, Slot};
use rho_other_agents::claude_runtime::{
    rate_limit::{self, RateLimitState},
    window_kind::WindowKind,
};
use rho_sessions::credential_store::{self, AppCredentialStore};

#[derive(Clone, Copy)]
pub(crate) struct Profiles {
    pub audience: super::cliproxyapi::Audience,
    pub claude: bool,
    pub agy: bool,
}

/// Resolve the caller's current policy for each read, while the returned
/// store pins the chosen backend for the lifetime of an individual request.
#[derive(Clone)]
pub(crate) struct Credentials {
    pub resolve: Arc<dyn Fn() -> Option<Arc<dyn CredentialStore>> + Send + Sync>,
    /// A client pin and a mutable default can select the same store now,
    /// but only one follows a settings change. Never share their in-flight check.
    pub pinned: bool,
}

pub(crate) struct Limits {
    slots: BTreeMap<UsageProviderKind, Slot>,
    monitor: super::cliproxyapi::Monitor,
    client: OnceLock<Result<reqwest::Client, reqwest::Error>>,
}

impl Default for Limits {
    fn default() -> Self {
        use UsageProviderKind::*;
        let files = ProviderLimits::all()
            .iter()
            .map(|limits| File(limits.provider.name));
        Self {
            slots: [Codex, OpenCodeGo, Xai, Antigravity, ClaudeCode]
                .into_iter()
                .chain(files)
                .map(|kind| (kind, Slot::default()))
                .collect(),
            client: OnceLock::new(),
            monitor: Default::default(),
        }
    }
}

impl UsageProviderKind {
    fn section(self) -> LimitsSection {
        let (id, label) = match self {
            Self::Codex => ("codex", CodexUsage::PROVIDER),
            Self::File(id) => {
                let provider = rho_providers::provider::provider_descriptor(id);
                (id, provider.map_or(id, |provider| provider.display_name))
            }
            Self::OpenCodeGo => ("opencode-go", OpenCodeGoUsage::PROVIDER),
            Self::Xai => ("xai", XaiUsage::PROVIDER),
            Self::Antigravity => ("antigravity", agy::PROVIDER),
            Self::ClaudeCode => ("claude-code", "Claude Code"),
        };
        LimitsSection::new(LimitsSectionId::new(id.into()), label.into())
    }
}

impl Limits {
    pub(crate) async fn read_device(
        &self,
        refresh: Option<LimitsSectionId>,
    ) -> Result<LimitsReadResponse, RpcError> {
        let section = self
            .monitor
            .read(super::cliproxyapi::Audience::Device, refresh)
            .await?;
        Ok(LimitsReadResponse::new(section.into_iter().collect()))
    }

    pub(crate) async fn read(
        &self,
        refresh: Option<LimitsSectionId>,
        credentials: Credentials,
        profiles: Profiles,
    ) -> Result<LimitsReadResponse, RpcError> {
        if refresh.is_some() {
            return self.collect(refresh, &credentials, profiles).await;
        }

        // A passive read is one view: don't combine a file-store row and an
        // OS-store row if the default changes during the credential sweep.
        let resolve = credentials.resolve.clone();
        let selected = rho_other_agents::read_worker::read_off_workers(move || resolve())
            .await
            .ok()
            .flatten();
        let backend = selected
            .as_ref()
            .and_then(|store| store.environment_variable(credential_store::ENV_BACKEND));
        let snapshot = Credentials {
            resolve: Arc::new(move || selected.clone()),
            pinned: credentials.pinned,
        };
        let result = self.collect(None, &snapshot, profiles).await?;
        if backend.is_some() && !credentials.pinned {
            let current = rho_other_agents::read_worker::read_off_workers(move || {
                (credentials.resolve)()?.environment_variable(credential_store::ENV_BACKEND)
            })
            .await
            .ok()
            .flatten();
            if current != backend {
                return Err(RpcError::new(
                    ErrorCode::InternalError,
                    "credential store changed during limits read",
                ));
            }
        }
        Ok(result)
    }

    async fn collect(
        &self,
        refresh: Option<LimitsSectionId>,
        credentials: &Credentials,
        profiles: Profiles,
    ) -> Result<LimitsReadResponse, RpcError> {
        let mut sections = Vec::new();
        for (&kind, slot) in &self.slots {
            let row = kind.section();
            if refresh.as_ref().is_some_and(|id| *id != row.id) {
                continue;
            }
            let live = refresh.is_some();
            let read = match kind {
                UsageProviderKind::ClaudeCode => claude(slot, row, profiles.claude, live).await,
                UsageProviderKind::Antigravity => antigravity(slot, row, profiles.agy, live).await,
                UsageProviderKind::Codex => {
                    self.http::<CodexUsage>(slot, row, credentials, live).await
                }
                UsageProviderKind::File(id) => {
                    let limits = ProviderLimits::all();
                    match limits.iter().find(|limits| limits.provider.name == id) {
                        Some(limits) => self.file(limits, slot, row, credentials, live).await,
                        None => None,
                    }
                }
                UsageProviderKind::OpenCodeGo => {
                    self.http::<OpenCodeGoUsage>(slot, row, credentials, live)
                        .await
                }
                UsageProviderKind::Xai => self.http::<XaiUsage>(slot, row, credentials, live).await,
            };
            sections.extend(read);
            if live {
                return Ok(LimitsReadResponse::new(sections));
            }
        }
        sections.extend(self.monitor.read(profiles.audience, refresh).await?);
        Ok(LimitsReadResponse::new(sections))
    }

    fn client(&self) -> &Result<reqwest::Client, reqwest::Error> {
        // Same per-request bound as Rho's other fixed-host web reads
        // (tools/web/util.rs), including token exchanges and retries.
        self.client.get_or_init(|| {
            rho_sessions::web_client::no_redirect_builder()
                .timeout(Duration::from_secs(30))
                .build()
        })
    }

    /// As [`Self::http`], for a provider whose file reads its limits.
    async fn file(
        &self,
        limits: &'static ProviderLimits,
        slot: &Slot,
        mut row: LimitsSection,
        credentials: &Credentials,
        live: bool,
    ) -> Option<LimitsSection> {
        let Ok((store, login, binding)) = signed_in(limits, credentials).await.transpose()? else {
            return unavailable(row);
        };
        row.refreshable = true;
        row.sample = slot.last(binding);
        if !live {
            return Some(row);
        }
        let request = async {
            let Ok(client) = self.client() else {
                return unavailable(row.clone());
            };
            let result = super::read_file_limits(client, limits, &login).await;
            // Asking may have renewed the sign-in, and the person may have
            // signed out or in meanwhile.
            let Ok((_, _, current)) = signed_in(limits, credentials).await.transpose()? else {
                let mut failed = row.clone();
                failed.sample = None;
                return unavailable(failed);
            };
            let used = key(
                credentials.pinned,
                store.as_ref(),
                /*source*/ None,
                &login.identity().await,
            );
            if current != used {
                return None;
            }
            let result = result.map_err(|error| error.failure());
            Some(finish(slot, current, row.clone(), result))
        };
        match slot.refresh(binding, request).await {
            Ok(result) => result,
            Err(_) => unavailable(row),
        }
    }

    async fn http<P: UsageProvider>(
        &self,
        slot: &Slot,
        mut row: LimitsSection,
        credentials: &Credentials,
        live: bool,
    ) -> Option<LimitsSection> {
        let Ok((store, mut tokens, source)) =
            configured::<P>(credentials.clone()).await.transpose()?
        else {
            return unavailable(row);
        };
        let binding = key(credentials.pinned, store.as_ref(), Some(source), &tokens);
        row.refreshable = true;
        row.sample = slot.last(binding);
        if !live {
            return Some(row);
        }
        let request = async {
            let Ok(client) = self.client() else {
                return unavailable(row.clone());
            };
            let result = TokenUsageSource::<P>::new(client.clone())
                .fetch_with_tokens(store.clone(), &mut tokens, source)
                .await;
            settle::<P>(
                credentials,
                slot,
                row.clone(),
                store.as_ref(),
                &tokens,
                source,
                result,
            )
            .await
        };
        match slot.refresh(binding, request).await {
            Ok(result) => result,
            Err(_) => unavailable(row),
        }
    }
}

/// The sign-in that `limits` are asked with, if there is one.
async fn signed_in(
    limits: &'static ProviderLimits,
    credentials: &Credentials,
) -> Result<Option<(Arc<dyn CredentialStore>, LimitsLogin, Binding)>, super::UsageLimitsError> {
    let resolve = credentials.resolve.clone();
    let found = rho_other_agents::read_worker::read_off_workers(move || {
        let store = resolve().ok_or(super::UsageLimitsError::StoreUnavailable)?;
        AppCredentialStore::reread_external_logins();
        let login = limits
            .login(store.clone())
            .map_err(|_| super::UsageLimitsError::InvalidReport)?;
        Ok::<_, super::UsageLimitsError>(login.map(|login| (store, login)))
    })
    .await??;
    let Some((store, login)) = found else {
        return Ok(None);
    };
    let identity = login.identity().await;
    let binding = key(
        credentials.pinned,
        store.as_ref(),
        /*source*/ None,
        &identity,
    );
    Ok(Some((store, login, binding)))
}

async fn settle<P: UsageProvider>(
    credentials: &Credentials,
    slot: &Slot,
    row: LimitsSection,
    store: &dyn CredentialStore,
    tokens: &P::Tokens,
    source: TokenAuthSource,
    result: Result<ProviderUsageLimits, super::UsageLimitsError>,
) -> Option<LimitsSection> {
    // A client can cancel before logout without stopping this RPC.
    // Compare against the post-rotation token, not the preflight one.
    let Ok((selected, current, active)) = configured::<P>(credentials.clone()).await.transpose()?
    else {
        let mut failed = row;
        failed.sample = None;
        return unavailable(failed);
    };
    let updated = key(credentials.pinned, store, Some(source), tokens);
    if key(
        credentials.pinned,
        selected.as_ref(),
        Some(active),
        &current,
    ) != updated
    {
        return None;
    }
    Some(finish(
        slot,
        updated,
        row,
        result.map_err(|error| error.failure()),
    ))
}

async fn configured<P: UsageProvider>(
    credentials: Credentials,
) -> Result<Option<(Arc<dyn CredentialStore>, P::Tokens, TokenAuthSource)>, super::UsageLimitsError>
{
    rho_other_agents::read_worker::read_off_workers(move || {
        let store = (credentials.resolve)().ok_or(super::UsageLimitsError::StoreUnavailable)?;
        AppCredentialStore::reread_external_logins();
        Ok(P::configured_tokens(store.as_ref())?.map(|(tokens, source)| (store, tokens, source)))
    })
    .await?
}

// Only in memory. Don't retain the credential itself for the lifetime of the daemon.
fn key(
    pinned: bool,
    store: &dyn CredentialStore,
    source: Option<TokenAuthSource>,
    tokens: &impl serde::Serialize,
) -> Binding {
    let mut digest = Sha256::new();
    let backend = store.environment_variable(credential_store::ENV_BACKEND);
    digest.update(
        serde_json::to_vec(&(pinned, backend, source, tokens))
            .expect("token fields are JSON values"),
    );
    Binding::Credentials(digest.finalize().into())
}

fn unavailable(mut row: LimitsSection) -> Option<LimitsSection> {
    row.failure = Some(LimitsFailure::Unavailable);
    Some(row)
}

fn finish(
    slot: &Slot,
    binding: Binding,
    mut row: LimitsSection,
    result: Result<ProviderUsageLimits, LimitsFailure>,
) -> LimitsSection {
    match result {
        Ok(limits) if limits.partial && limits.windows.is_empty() => {
            row.failure = Some(LimitsFailure::Unavailable);
        }
        Ok(limits) => {
            let mut partial = limits.partial;
            let windows = limits
                .windows
                .into_iter()
                .map(|window| {
                    let mut meter = LimitsWindow::new(window.label);
                    meter.remaining_percent =
                        window.remaining_percent.filter(|value| value.is_finite());
                    partial |=
                        window.remaining_percent.is_some() && meter.remaining_percent.is_none();
                    meter.resets_at_unix = window.resets_at_unix;
                    meter.note = window.note;
                    meter
                })
                .collect();
            let mut sample = LimitsSample::new(LimitsOrigin::Live, now_unix(), windows);
            sample.partial = partial;
            slot.remember(binding, &sample);
            row.sample = Some(sample);
        }
        Err(failure) => row.failure = Some(failure),
    }
    row
}

async fn antigravity(
    slot: &Slot,
    mut row: LimitsSection,
    allowed: bool,
    live: bool,
) -> Option<LimitsSection> {
    let agy = tokio::task::spawn_blocking(agy::installed).await.ok()??;
    if !allowed {
        return unavailable(row);
    }
    row.refreshable = true;
    row.sample = slot.last(Binding::Machine);
    if !live {
        return Some(row);
    }
    let request = async {
        let result = agy::fetch_limits(&agy).await;
        Some(finish(slot, Binding::Machine, row.clone(), result))
    };
    match slot.refresh(Binding::Machine, request).await {
        Ok(result) => result,
        Err(_) => unavailable(row),
    }
}

async fn claude(
    slot: &Slot,
    mut row: LimitsSection,
    allowed: bool,
    live: bool,
) -> Option<LimitsSection> {
    let (installed, disk) =
        tokio::task::spawn_blocking(|| (usage_probe::installed(), rate_limit::load()))
            .await
            .ok()?;
    if !allowed {
        return (installed.is_some() || disk.is_some())
            .then(|| unavailable(row))
            .flatten();
    }
    row.sample = disk
        .as_ref()
        .and_then(|state| claude_sample(state, rate_limit::now_unix()));
    row.refreshable = installed.is_some()
        && !row
            .sample
            .as_ref()
            .is_some_and(|s| s.origin == LimitsOrigin::Live);
    if !row.refreshable || !live {
        return (row.refreshable || row.sample.is_some()).then_some(row);
    }
    let adapter = installed?;
    let request = async {
        let mut row = row.clone();
        match usage_probe::fetch_usage(&adapter).await {
            Ok(usage_probe::UsageProbeOutcome::Ready(state)) => {
                row.sample = claude_sample(&state, rate_limit::now_unix());
                row.refreshable = false;
            }
            Ok(usage_probe::UsageProbeOutcome::SignedOut) => {
                row.failure = Some(LimitsFailure::SignedOut);
            }
            Err(_) => {
                row.sample = tokio::task::spawn_blocking(rate_limit::load)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|state| claude_sample(&state, rate_limit::now_unix()));
                row.failure = Some(LimitsFailure::Unavailable);
            }
        }
        Some(row)
    };
    match slot.refresh(Binding::Machine, request).await {
        Ok(result) => result,
        Err(_) => unavailable(row),
    }
}

fn claude_sample(state: &RateLimitState, now: i64) -> Option<LimitsSample> {
    let at = state.section_age_unix()?;
    let live = state
        .last_probe_unix
        .is_some_and(|probe| usage_probe::live_is_fresh(probe, now));
    let origin = if live {
        LimitsOrigin::Live
    } else {
        LimitsOrigin::Observed
    };
    let windows: Vec<_> = state
        .sorted_windows()
        .into_iter()
        .filter(|window| {
            state
                .last_probe_unix
                .is_none_or(|probe| window.observed_at_unix >= probe)
        })
        .enumerate()
        .map(|(index, window)| {
            let info = &window.info;
            let label = match WindowKind::from_key(info.window_key()) {
                WindowKind::Other(_) => format!("Window {}", index + 1),
                known => known.label(),
            };
            let mut meter = LimitsWindow::new(label);
            meter.remaining_percent = info.remaining_percent();
            meter.resets_at_unix = info.resets_at;
            meter.observed_at_unix = (!live).then_some(window.observed_at_unix);
            let mut notes = Vec::new();
            match info.status.as_deref() {
                Some("allowed_warning" | "warning") => notes.push("warning"),
                Some("critical") => notes.push("critical"),
                Some("rejected") => notes.push("limited"),
                _ => {}
            }
            if info.is_using_overage == Some(true) {
                notes.push("using overage");
            }
            meter.note = (!notes.is_empty()).then(|| notes.join(", "));
            meter
        })
        .collect();
    (live || !windows.is_empty()).then(|| LimitsSample::new(origin, at, windows))
}

#[cfg(test)]
#[path = "collector_tests.rs"]
mod tests;
