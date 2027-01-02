use pretty_assertions::assert_eq;
use serde_json::json;

use super::super::tests::TestStore;
use super::*;
use rho_providers::credentials::{save_xai_tokens, XaiTokens};

fn xai_tokens(access_token: &str) -> XaiTokens {
    XaiTokens {
        access_token: access_token.into(),
        refresh_token: None,
        expires_at_unix: None,
        id_token: None,
    }
}

// Covers: observed rows retain their age and can have no percentage; the
// last probe removes older plan-only windows. Unknown text isn't safe wire copy.
// Owner: conversion from Claude observations to a limits sample.
#[test]
fn observed_windows_keep_their_ages_and_only_known_labels() {
    let mut state = RateLimitState::default();
    for (at, info) in [
        (
            990,
            json!({"rateLimitType":"seven_day_fable", "utilization":0.1}),
        ),
        (
            1000,
            json!({"rateLimitType":"five_hour", "status":"allowed_warning", "utilization":0.25}),
        ),
        (
            1010,
            json!({"rateLimitType":"private-key", "status":"private-status", "isUsingOverage":true}),
        ),
    ] {
        state.merge_window(rate_limit::RateLimitObservation::with_order(
            serde_json::from_value(info).unwrap(),
            at * 1_000_000_000,
            1,
            "test",
        ));
    }
    state.last_probe_unix = Some(1_000);
    let live = claude_sample(&state, 1_015).unwrap();
    assert_eq!(live.origin, LimitsOrigin::Live);
    let stale = claude_sample(&state, 1_600).unwrap();
    let mut warning = LimitsWindow::new("5-hour".into());
    warning.remaining_percent = Some(75.0);
    warning.note = Some("warning".into());
    warning.observed_at_unix = Some(1_000);
    let mut other = LimitsWindow::new("Window 2".into());
    other.note = Some("using overage".into());
    other.observed_at_unix = Some(1_010);
    assert_eq!(
        stale,
        LimitsSample::new(LimitsOrigin::Observed, 1_000, vec![warning, other])
    );
}

// Covers: an invalid reported row must not turn into a complete, cacheable
// empty response, nor displace earlier good windows when another meter works.
// Owner: provider conversion through cache promotion.
#[tokio::test]
async fn unusable_reported_meters_are_partial_but_absent_meters_are_not() {
    use super::super::{file_bars, tests::file_limits, XaiBillingPayload};
    let mixed = json!({
        "limits": [{"detail":{"limit":100,"remaining":25,"resetTime":"invalid"}}],
        "usage":{"limit":100,"remaining":0,"resetTime":"2026-01-02T03:04:05Z"}
    });
    let nonsense = json!({"limits": "nonsense"});
    let malformed: XaiBillingPayload =
        serde_json::from_value(json!({"creditUsagePercent":12,"billingPeriodEnd":"invalid"}))
            .unwrap();
    let (kimi, opencode) = (file_limits("kimi-code"), file_limits("opencode-go"));
    let absent = json!({"usage":{"rolling":{"percent":10}}});
    let missing = json!({"usage":{"rolling":{"status":"rate-limited"}}});
    for (report, expected) in [
        (file_bars(kimi, mixed).await, vec![Some(0.)]),
        (file_bars(kimi, nonsense).await, vec![]),
        (Ok(malformed.windows()), vec![]),
        (file_bars(opencode, missing).await, vec![]),
    ] {
        let slot = Slot::default();
        let binding = Binding::Credentials([1; 32]);
        let mut old = LimitsWindow::new("Weekly".into());
        old.remaining_percent = Some(62.0);
        let previous = LimitsSample::new(LimitsOrigin::Cached, 123, vec![old]);
        slot.remember(binding, &previous);
        let mut row = UsageProviderKind::File("kimi-code").section();
        row.sample = slot.last(binding);
        let reply = finish(&slot, binding, row, report.map_err(|e| e.failure()));
        if expected.is_empty() {
            assert_eq!(reply.failure, Some(LimitsFailure::Unavailable));
            assert_eq!(reply.sample, Some(previous.clone()));
        } else {
            let current = reply.sample.unwrap();
            assert!(current.partial);
            assert_eq!(
                current
                    .windows
                    .iter()
                    .map(|w| w.remaining_percent)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        assert_eq!(slot.last(binding), Some(previous));
    }
    assert!(!file_bars(opencode, absent).await.unwrap().partial);
}

// Covers: a settings change while a provider is answering must not publish
// an old account. The old store still has its token after the switch.
// Owner: daemon credential selection and publication fence.
#[tokio::test]
async fn switching_store_during_refresh_invalidates_only_a_default_selection() {
    use std::sync::Mutex;

    let store = |secret| {
        let store = Arc::new(TestStore::default());
        save_xai_tokens(store.as_ref(), &xai_tokens(secret)).unwrap();
        store as Arc<dyn CredentialStore>
    };
    for pinned in [false, true] {
        let chosen = store("original");
        let selected = Arc::new(Mutex::new(chosen.clone()));
        let credentials = Credentials {
            pinned,
            resolve: {
                let selected = selected.clone();
                Arc::new(move || {
                    Some(if pinned {
                        chosen.clone()
                    } else {
                        selected.lock().unwrap().clone()
                    })
                })
            },
        };
        let slot = Slot::default();
        let (started, waiting) = tokio::sync::oneshot::channel();
        let (release, answer) = tokio::sync::oneshot::channel();
        let fetch = async {
            let (store, tokens, source) = configured::<XaiUsage>(credentials.clone())
                .await
                .unwrap()
                .unwrap();
            started.send(()).unwrap();
            let result = answer.await.unwrap();
            let row = UsageProviderKind::Xai.section();
            let published = settle::<XaiUsage>(
                &credentials,
                &slot,
                row,
                store.as_ref(),
                &tokens,
                source,
                result,
            )
            .await;
            let cached = slot.last(key(pinned, store.as_ref(), Some(source), &tokens));
            (published.is_some(), cached.is_some())
        };
        let switch = async {
            waiting.await.unwrap();
            *selected.lock().unwrap() = store("replacement");
            release.send(Ok(ProviderUsageLimits::default())).unwrap();
        };
        let (found, ()) = tokio::join!(fetch, switch);
        assert_eq!(found, (pinned, pinned));
    }
}

// Covers: even identical keys must not share an in-flight result if one
// caller's key follows store changes and the other's is an environment override.
// Owner: credential binding and refresh coalescing.
#[tokio::test]
async fn a_stored_key_cannot_join_an_environment_refresh() {
    let store = TestStore::default();
    save_xai_tokens(&store, &xai_tokens("initial")).unwrap();
    let binding = |value| {
        let (tokens, source) = XaiUsage::configured_tokens_from(&store, value)
            .unwrap()
            .unwrap();
        key(/*pinned*/ false, &store, Some(source), &tokens)
    };
    let slot = Slot::default();
    let (go, wait) = tokio::sync::oneshot::channel();
    let read = slot.refresh(binding(Some("initial".into())), async {
        wait.await.unwrap();
        Some(UsageProviderKind::Xai.section())
    });
    let replace = async {
        let stored = slot.refresh(binding(None), async { panic!("concurrent probe") });
        save_xai_tokens(&store, &xai_tokens("replacement")).unwrap();
        go.send(()).unwrap();
        stored.await
    };
    let (env, stored) = tokio::join!(biased; read, replace);
    assert!(env.unwrap().is_some());
    assert!(stored.is_err());
}

// Covers: a snapshot that straddles a default-store change cannot be shown
// as one consistent view. Owner: daemon snapshot assembly.
#[tokio::test]
async fn snapshot_is_discarded_when_the_default_store_changes() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let initial = AtomicBool::new(true);
    let credentials = Credentials {
        pinned: false,
        resolve: Arc::new(move || {
            let mut store = TestStore::default();
            store.backend = Some(
                if initial.swap(false, Ordering::Relaxed) {
                    "file"
                } else {
                    "os"
                }
                .into(),
            );
            Some(Arc::new(store))
        }),
    };
    let profiles = Profiles {
        audience: super::super::cliproxyapi::Audience::Local,
        claude: false,
        agy: false,
    };
    let limits = Limits {
        slots: [UsageProviderKind::Codex, UsageProviderKind::Xai]
            .into_iter()
            .map(|kind| (kind, Slot::default()))
            .collect(),
        ..Limits::default()
    };
    assert_eq!(
        limits
            .read(None, credentials, profiles)
            .await
            .unwrap_err()
            .error_code(),
        Some(ErrorCode::InternalError)
    );
}
