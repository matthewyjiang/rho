use super::*;
use crate::usage::{RequestOutcome, SqliteUsageRecorder, UsageEvent, UsageRecorder};
use pretty_assertions::assert_eq;
use rho_providers::model::models_dev::{self, ModelCost};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

// Covers: dropping the first hour or counting the unfinished hour at a UTC rollover.
// Owner: history grid.
#[test]
fn completed_hours_and_partial_last_dates() {
    let midnight = 20_000 * DAY;
    for (period, hours, start, buckets) in [
        (UsagePeriod::Hours24, 3, midnight - 21 * HOUR, 24),
        (UsagePeriod::Days7, 0, midnight - 7 * DAY, 7),
        (UsagePeriod::Days30, 23, midnight - 29 * DAY, 30),
        (UsagePeriod::Days90, 1, midnight - 89 * DAY, 90),
    ] {
        let end = midnight + hours * HOUR;
        let step = if period == UsagePeriod::Hours24 {
            HOUR
        } else {
            DAY
        };
        let mut expected: Vec<_> = (0..buckets).map(|i| start + i * step).collect();
        expected.push(end);
        assert_eq!(period.edges_ms(end + HOUR - 1), Some(expected));
    }
}

// Covers: adding daily, provider or parent session counts, or disclosing a private route.
// Owner: the ledger projection, independent of retained transcripts.
#[test]
fn attempts_keep_one_identity_across_days_and_providers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger");
    let recorder = SqliteUsageRecorder::new(&path).unwrap();
    let end = 20_000 * DAY;
    let start = end - 7 * DAY;
    for (at, provider, workspace, session) in [
        (start - 1, "ollama", "private", "outside"),
        (start, "anthropic", "private", "parent"),
        (start + DAY, "anthropic", "private", "parent"),
        (end - 1, "anthropic", "private", "child"),
        (end - 1, "anthropic", "private2", "parent"),
        (end - 1, "private", "private", "parent"),
        (end - 1, "anthropic-private", "", "fork"),
        (end, "ollama", "private", "outside"),
    ] {
        let mut event = UsageEvent::new(
            provider,
            "private",
            "private",
            RequestOutcome::Failed,
            ModelUsage::default(),
        );
        event.occurred_at_ms = at;
        event.workspace_path = Some(workspace.into());
        event.session_id = Some(session.into());
        event.parent_session_id = (session == "child").then(|| "parent".into());
        recorder.record(&event).unwrap();
        recorder.record(&event).unwrap();
    }
    let result = models_dev::with_models_dev_cache_dir_for_tests(dir.path().to_owned(), || {
        load_usage_history(&path, UsagePeriod::Days7, end)
    })
    .unwrap();
    assert!(!serde_json::to_string(&result).unwrap().contains("private"));
    assert_eq!(
        result.sessions,
        UsageSessions {
            distinct: 3,
            missing_requests: 1
        }
    );
    let groups: Vec<_> = result
        .providers
        .iter()
        .map(|p| {
            (
                p.provider,
                p.sessions,
                p.buckets.iter().map(|b| b.requests).collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        groups,
        vec![
            (
                UsageProvider::Anthropic,
                UsageSessions {
                    distinct: 3,
                    missing_requests: 0
                },
                vec![1, 1, 0, 0, 0, 0, 2]
            ),
            (
                UsageProvider::Other,
                UsageSessions {
                    distinct: 1,
                    missing_requests: 1
                },
                vec![0, 0, 0, 0, 0, 0, 2]
            ),
        ]
    );
}

// Covers: a single attempt overflows before bucket addition.
// Owner: history accounting; /spend retains its saturating arithmetic.
#[test]
fn unrepresentable_attempts_fail_the_snapshot() {
    let max = i64::MAX as u64;
    for usage in [
        ModelUsage {
            input_tokens: Some(max),
            output_tokens: Some(max),
            cache_read_tokens: Some(max),
            ..Default::default()
        },
        ModelUsage {
            input_tokens: Some(max),
            ..Default::default()
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger");
        let mut event = UsageEvent::new(
            "anthropic",
            "overflow",
            "agent",
            RequestOutcome::Completed,
            usage,
        );
        event.occurred_at_ms = DAY;
        SqliteUsageRecorder::new(&path)
            .unwrap()
            .record(&event)
            .unwrap();
        models_dev::with_models_dev_cache_dir_for_tests(dir.path().to_owned(), || {
            let mut metadata = ModelMetadata::default();
            metadata.cost_default = Some(ModelCost {
                input_micros_per_m: Some(3_000_000),
                ..Default::default()
            });
            models_dev::write_cached_model_metadata_for_tests("anthropic", "overflow", &metadata);
            assert!(load_usage_history(&path, UsagePeriod::Hours24, DAY + HOUR).is_err());
        });
    }
}

// Covers: false free estimates, fallback token double counting and filter-dependent prices.
// Owner: the history report, compared to /spend on the same fixed UTC fixture.
#[test]
fn history_shares_spend_pricing_but_reports_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger");
    let recorder = SqliteUsageRecorder::new(&path).unwrap();
    let end = 20_000 * DAY + HOUR;
    let mut source = UsageEvent::new(
        "anthropic",
        "fixture",
        "agent",
        RequestOutcome::Completed,
        ModelUsage::default(),
    );
    source.occurred_at_ms = end - 30 * DAY;
    recorder.record(&source).unwrap();
    for usage in [
        ModelUsage {
            cost_usd_micros: Some(0),
            total_tokens: Some(0),
            ..Default::default()
        },
        ModelUsage {
            input_tokens: Some(5),
            output_tokens: Some(2),
            cache_read_tokens: Some(4),
            cache_write_tokens: Some(0),
            total_tokens: Some(11),
            ..Default::default()
        },
        ModelUsage {
            input_tokens: Some(5),
            output_tokens: Some(0),
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            ..Default::default()
        },
        ModelUsage::default(),
    ] {
        let mut event = UsageEvent::new(
            "private",
            "proxy/fixture",
            "compaction",
            RequestOutcome::Cancelled,
            usage,
        );
        event.occurred_at_ms = end - 1;
        recorder.record(&event).unwrap();
    }
    models_dev::with_models_dev_cache_dir_for_tests(dir.path().to_owned(), || {
        let mut metadata = ModelMetadata::default();
        metadata.cost_default = Some(ModelCost {
            input_micros_per_m: Some(1_000_000),
            ..Default::default()
        });
        metadata.long_context_threshold = Some(5);
        metadata.cost_long_context = Some(ModelCost {
            input_micros_per_m: Some(2_000_000),
            output_micros_per_m: Some(3_000_000),
            ..Default::default()
        });
        models_dev::write_cached_model_metadata_for_tests("anthropic", "fixture", &metadata);
        let result = load_usage_history(&path, UsagePeriod::Hours24, end).unwrap();
        let bucket = result.providers[0].buckets[23];
        assert_eq!(
            bucket,
            UsageBucket {
                requests: 4,
                total: UsageTokens {
                    tokens: 16,
                    missing_requests: 1
                },
                input: UsageTokens {
                    tokens: 10,
                    missing_requests: 2
                },
                output: UsageTokens {
                    tokens: 2,
                    missing_requests: 2
                },
                cache_read: UsageTokens {
                    tokens: 4,
                    missing_requests: 2
                },
                cache_write: UsageTokens {
                    tokens: 0,
                    missing_requests: 2
                },
                cost: UsageCost {
                    reported_requests: 1,
                    estimated_requests: 2,
                    incomplete_estimates: 1,
                    borrowed_estimates: 2,
                    estimated_usd_micros: 21,
                    unpriced_requests: 1,
                    ..Default::default()
                },
            }
        );
        let now = chrono::DateTime::from_timestamp_millis(end)
            .unwrap()
            .naive_utc();
        let spend = load_spend_reports(&path, &chrono::Utc, now, |provider, _| {
            if provider == "anthropic" {
                RoutePricing::Catalog(Arc::new(metadata.clone()))
            } else {
                RoutePricing::Unknown
            }
        })
        .unwrap();
        let totals = spend.get(SpendRange::Today).totals;
        assert_eq!(
            (totals.tokens, totals.computed_usd_micros),
            (bucket.total.tokens, bucket.cost.estimated_usd_micros)
        );
    });
}
