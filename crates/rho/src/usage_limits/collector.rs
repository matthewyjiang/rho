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
    now_unix, CodexUsage, CredentialStore, KimiUsage, OpenCodeGoUsage, ProviderUsageLimits,
    TokenUsageSource, UsageFailure, UsageProvider, UsageProviderKind, XaiUsage,
};
use crate::{
    antigravity_runtime::usage as agy,
    claude_runtime::{
        rate_limit::{self, RateLimitState},
        usage_probe,
        window_kind::WindowKind,
    },
    credential_store::{self, AppCredentialStore},
    usage_limits_cache::{Binding, Slot},
};

#[derive(Clone, Copy)]
pub(crate) struct Profiles {
    pub claude: bool,
    pub agy: bool,
}

pub(crate) struct Limits {
    slots: BTreeMap<UsageProviderKind, Slot>,
    client: OnceLock<Result<reqwest::Client, reqwest::Error>>,
}

impl Default for Limits {
    fn default() -> Self {
        use UsageProviderKind::*;
        Self {
            slots: [Codex, KimiCode, OpenCodeGo, Xai, Antigravity, ClaudeCode]
                .into_iter()
                .map(|kind| (kind, Slot::default()))
                .collect(),
            client: OnceLock::new(),
        }
    }
}

impl UsageProviderKind {
    fn section(self) -> LimitsSection {
        let (id, label) = match self {
            Self::Codex => ("codex", CodexUsage::PROVIDER),
            Self::KimiCode => ("kimi-code", KimiUsage::PROVIDER),
            Self::OpenCodeGo => ("opencode-go", OpenCodeGoUsage::PROVIDER),
            Self::Xai => ("xai", XaiUsage::PROVIDER),
            Self::Antigravity => ("antigravity", agy::PROVIDER),
            Self::ClaudeCode => ("claude-code", "Claude Code"),
        };
        LimitsSection::new(LimitsSectionId::new(id.into()), label.into())
    }
}

impl Limits {
    pub(crate) async fn read(
        &self,
        refresh: Option<LimitsSectionId>,
        store: Option<Arc<dyn CredentialStore>>,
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
                UsageProviderKind::Codex => self.http::<CodexUsage>(slot, row, &store, live).await,
                UsageProviderKind::KimiCode => {
                    self.http::<KimiUsage>(slot, row, &store, live).await
                }
                UsageProviderKind::OpenCodeGo => {
                    self.http::<OpenCodeGoUsage>(slot, row, &store, live).await
                }
                UsageProviderKind::Xai => self.http::<XaiUsage>(slot, row, &store, live).await,
            };
            sections.extend(read);
            if live {
                return Ok(LimitsReadResponse::new(sections));
            }
        }
        if refresh.is_some() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "unknown limits section",
            ));
        }
        Ok(LimitsReadResponse::new(sections))
    }

    async fn http<P: UsageProvider>(
        &self,
        slot: &Slot,
        mut row: LimitsSection,
        store: &Option<Arc<dyn CredentialStore>>,
        live: bool,
    ) -> Option<LimitsSection> {
        let Some(store) = store else {
            return unavailable(row);
        };
        let Ok((mut tokens, source)) = configured::<P>(store.clone()).await.transpose()? else {
            return unavailable(row);
        };
        let binding = key(store.as_ref(), &tokens);
        row.refreshable = true;
        row.sample = slot.last(binding);
        if !live {
            return Some(row);
        }
        let request = async {
            // Same per-request bound as Rho's other fixed-host web reads
            // (tools/web/util.rs), including token exchanges and retries.
            let Ok(client) = self.client.get_or_init(|| {
                crate::web_client::no_redirect_builder()
                    .timeout(Duration::from_secs(30))
                    .build()
            }) else {
                return unavailable(row.clone());
            };
            let result = TokenUsageSource::<P>::new(client.clone())
                .fetch_with_tokens(store.as_ref(), &mut tokens, source)
                .await;
            // A client can cancel before logout without stopping this RPC.
            // Compare against the post-rotation token, not the preflight one.
            let Ok(Some((current, active))) = configured::<P>(store.clone()).await else {
                return None;
            };
            let updated = key(store.as_ref(), &tokens);
            if source != active || key(store.as_ref(), &current) != updated {
                return None;
            }
            Some(finish(slot, updated, row.clone(), result))
        };
        match slot.refresh(binding, request).await {
            Ok(result) => result,
            Err(_) => unavailable(row),
        }
    }
}

async fn configured<P: UsageProvider>(
    store: Arc<dyn CredentialStore>,
) -> super::ConfiguredTokens<P::Tokens, P::Source> {
    credential_store::read_off_workers(move || {
        AppCredentialStore::reread_external_logins();
        P::configured_tokens(store.as_ref())
    })
    .await?
}

// Only in memory. Don't retain the credential itself for the lifetime of the daemon.
fn key(store: &dyn CredentialStore, tokens: &impl serde::Serialize) -> Binding {
    let mut digest = Sha256::new();
    let backend = store.environment_variable(credential_store::ENV_BACKEND);
    digest.update(serde_json::to_vec(&(backend, tokens)).expect("token fields are JSON values"));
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
    result: Result<ProviderUsageLimits, super::UsageLimitsError>,
) -> LimitsSection {
    match result {
        Ok(limits) => {
            let mut partial = false;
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
        Err(error) => row.failure = Some(error.failure().into()),
    }
    row
}

impl From<UsageFailure> for LimitsFailure {
    fn from(reason: UsageFailure) -> Self {
        match reason {
            UsageFailure::RateLimited => Self::RateLimited,
            UsageFailure::Other => Self::Unavailable,
        }
    }
}

async fn antigravity(
    slot: &Slot,
    mut row: LimitsSection,
    allowed: bool,
    live: bool,
) -> Option<LimitsSection> {
    tokio::task::spawn_blocking(agy::installed).await.ok()??;
    if !allowed {
        return unavailable(row);
    }
    row.refreshable = true;
    row.sample = slot.last(Binding::Machine);
    if !live {
        return Some(row);
    }
    let request = async {
        let result = agy::fetch_limits().await.transpose()?;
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
        return (installed || disk.is_some())
            .then(|| unavailable(row))
            .flatten();
    }
    row.sample = disk
        .as_ref()
        .and_then(|state| claude_sample(state, rate_limit::now_unix()));
    row.refreshable = installed
        && !row
            .sample
            .as_ref()
            .is_some_and(|s| s.origin == LimitsOrigin::Live);
    if !row.refreshable || !live {
        return (row.refreshable || row.sample.is_some()).then_some(row);
    }
    let request = async {
        let mut row = row.clone();
        match usage_probe::fetch_usage().await {
            Ok(usage_probe::UsageProbeOutcome::Ready(state)) => {
                row.sample = claude_sample(&state, rate_limit::now_unix());
                row.refreshable = false;
            }
            result => {
                row.sample = tokio::task::spawn_blocking(rate_limit::load)
                    .await
                    .ok()
                    .flatten()
                    .and_then(|state| claude_sample(&state, rate_limit::now_unix()));
                if let Err(error) = result {
                    row.failure = Some(error.failure().into());
                } else if row.sample.is_none() {
                    return None;
                }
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
                Some("allowed_warning") => notes.push("warning"),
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
