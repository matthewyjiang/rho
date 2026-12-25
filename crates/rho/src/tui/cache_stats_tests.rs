use pretty_assertions::assert_eq;
use rho_providers::model::{models_dev::ModelCost, ModelMetadata, ModelUsage};

use super::{CacheRebilled, CacheStatsTracker, CACHE_MISS_NOISE_FLOOR_TOKENS};

/// The usage of one completed model call, as the tracker observes it.
#[derive(Clone, Copy)]
struct Request {
    /// Uncached input tokens billed at the full rate.
    input: u64,
    /// `None` means the provider does not report cache accounting at all.
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

impl Request {
    const fn read(input: u64, cache_read: u64) -> Self {
        Self {
            input,
            cache_read: Some(cache_read),
            cache_write: Some(0),
        }
    }

    const fn write(cache_write: u64) -> Self {
        Self {
            input: 0,
            cache_read: Some(0),
            cache_write: Some(cache_write),
        }
    }

    /// Provider reports no cache fields at all (local model, plain OpenAI-compatible host).
    const fn without_cache_reporting(input: u64) -> Self {
        Self {
            input,
            cache_read: None,
            cache_write: None,
        }
    }
}

fn play(tracker: &mut CacheStatsTracker, requests: &[Request], metadata: Option<&ModelMetadata>) {
    for request in requests {
        tracker.usage_updated(&ModelUsage {
            input_tokens: Some(request.input),
            cache_read_tokens: request.cache_read,
            cache_write_tokens: request.cache_write,
            ..ModelUsage::default()
        });
        tracker.record_request(metadata);
    }
}

fn priced_metadata() -> ModelMetadata {
    let mut metadata = ModelMetadata::default();
    metadata.cost_default = Some(ModelCost {
        input_micros_per_m: Some(1_000_000),
        output_micros_per_m: Some(2_000_000),
        cache_read_micros_per_m: Some(100_000),
        cache_write_micros_per_m: Some(1_250_000),
    });
    metadata
}

struct Case {
    name: &'static str,
    requests: Vec<Request>,
    metadata: Option<fn() -> ModelMetadata>,
    rebilled: CacheRebilled,
}

const NONE: CacheRebilled = CacheRebilled {
    missed_tokens: 0,
    miss_count: 0,
    extra_cost_usd_micros: 0,
    unpriced_miss_count: 0,
};

// Covers: first request, full hits, the noise floor on both sides, providers
// that never report cache, shrunken prompts, and what a priced miss costs.
// Owner: tui cache-miss policy
#[test]
fn tracker_counts_only_real_misses() {
    let cases = vec![
        Case {
            name: "first request is never a miss",
            requests: vec![Request::read(50_000, 0)],
            metadata: None,
            rebilled: NONE,
        },
        Case {
            name: "full cache hit is not a miss",
            requests: vec![Request::write(40_000), Request::read(200, 40_000)],
            metadata: None,
            rebilled: NONE,
        },
        Case {
            name: "miss at the noise floor is ignored",
            requests: vec![
                Request::write(10_000),
                Request::read(
                    CACHE_MISS_NOISE_FLOOR_TOKENS,
                    10_000 - CACHE_MISS_NOISE_FLOOR_TOKENS,
                ),
            ],
            metadata: None,
            rebilled: NONE,
        },
        Case {
            name: "one token over the noise floor counts",
            requests: vec![
                Request::write(10_000),
                Request::read(
                    CACHE_MISS_NOISE_FLOOR_TOKENS + 1,
                    10_000 - CACHE_MISS_NOISE_FLOOR_TOKENS - 1,
                ),
            ],
            metadata: None,
            rebilled: CacheRebilled {
                missed_tokens: CACHE_MISS_NOISE_FLOOR_TOKENS + 1,
                miss_count: 1,
                extra_cost_usd_micros: 0,
                unpriced_miss_count: 1,
            },
        },
        Case {
            name: "providers that never report cache are never billed a miss",
            requests: vec![
                Request::without_cache_reporting(40_000),
                Request::without_cache_reporting(60_000),
            ],
            metadata: None,
            rebilled: NONE,
        },
        Case {
            // Regression: a session-scoped "saw cache" latch used to bill every
            // later request on a non-reporting provider as a full miss.
            name: "switching to a non-reporting provider after cache activity stays silent",
            requests: vec![
                Request::write(50_000),
                Request::read(200, 50_000),
                Request::without_cache_reporting(60_000),
                Request::without_cache_reporting(70_000),
            ],
            metadata: None,
            rebilled: NONE,
        },
        Case {
            name: "a shrunken prompt only re-bills what it actually sent",
            requests: vec![Request::write(50_000), Request::read(8_000, 0)],
            metadata: None,
            rebilled: CacheRebilled {
                missed_tokens: 8_000,
                miss_count: 1,
                extra_cost_usd_micros: 0,
                unpriced_miss_count: 1,
            },
        },
        Case {
            name: "a priced miss costs the input rate over the cache-read rate",
            requests: vec![Request::write(10_000), Request::read(2_000, 8_000)],
            metadata: Some(priced_metadata),
            rebilled: CacheRebilled {
                missed_tokens: 2_000,
                miss_count: 1,
                extra_cost_usd_micros: 1_800,
                unpriced_miss_count: 0,
            },
        },
        Case {
            name: "a missed prefix written back to cache uses the write rate",
            requests: vec![Request::write(10_000), Request::write(2_000)],
            metadata: Some(priced_metadata),
            rebilled: CacheRebilled {
                missed_tokens: 2_000,
                miss_count: 1,
                extra_cost_usd_micros: 2_300,
                unpriced_miss_count: 0,
            },
        },
    ];

    for case in &cases {
        let mut tracker = CacheStatsTracker::default();
        let metadata = case.metadata.map(|build| build());
        play(&mut tracker, &case.requests, metadata.as_ref());

        assert_eq!(tracker.rebilled(), &case.rebilled, "{}", case.name);
    }
}

// Covers: compaction rewrites the prefix, so the next request cannot be a miss,
// while session totals survive.
// Owner: tui cache-miss policy
#[test]
fn compaction_clears_the_prefix_but_keeps_session_totals() {
    let mut tracker = CacheStatsTracker::default();

    play(
        &mut tracker,
        &[Request::write(50_000), Request::read(20_000, 30_000)],
        None,
    );
    let after_miss = tracker.rebilled().clone();
    assert_eq!(after_miss.miss_count, 1);

    tracker.prompt_prefix_reset();
    play(&mut tracker, &[Request::read(60_000, 0)], None);

    assert_eq!(tracker.rebilled(), &after_miss);
}

// Covers: a request that never reported usage is not sampled, and a stale
// delta is not reused by the next call.
// Owner: tui cache-miss policy
#[test]
fn a_request_without_reported_usage_is_not_sampled() {
    let mut tracker = CacheStatsTracker::default();

    tracker.record_request(None);
    assert_eq!(tracker.rebilled(), &NONE);

    play(&mut tracker, &[Request::write(50_000)], None);
    // Second call reports no new usage, so the warm sample must not be replayed.
    tracker.record_request(None);

    assert_eq!(tracker.rebilled(), &NONE);
}
