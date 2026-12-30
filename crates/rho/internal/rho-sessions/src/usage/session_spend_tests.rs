use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_providers::model::{models_dev::ModelCost, ModelMetadata, ModelUsage};
use tempfile::TempDir;

use super::*;
use crate::usage::{RequestOutcome, SqliteUsageRecorder, UsageEvent, UsageRecorder};

/// A request of `session`, started by `parent`, on `provider`/`model`.
type Request<'a> = (Option<&'a str>, Option<&'a str>, &'a str, &'a str);

/// A price per million tokens each way, doubled past 200K input tokens.
fn catalog(micros_per_m: u64) -> RoutePricing {
    let cost = |micros| {
        Some(ModelCost {
            input_micros_per_m: Some(micros),
            output_micros_per_m: Some(micros),
            ..ModelCost::default()
        })
    };
    let mut metadata = ModelMetadata::default();
    metadata.cost_default = cost(micros_per_m);
    metadata.cost_long_context = cost(2 * micros_per_m);
    metadata.long_context_threshold = Some(200_000);
    RoutePricing::Catalog(Arc::new(metadata))
}

fn pricing(provider: &str, model: &str) -> RoutePricing {
    match (provider, model) {
        ("ollama", _) => RoutePricing::Local,
        ("anthropic", "opus") => catalog(5_000_000),
        // Comes before every other route that serves opus.
        ("aardvark", "opus") => catalog(7_000_000),
        ("xai", "grok") => catalog(1_000_000),
        _ => RoutePricing::Unknown,
    }
}

struct Ledger {
    _directory: TempDir,
    recorder: SqliteUsageRecorder,
    recorded: u64,
}

impl Ledger {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let recorder = SqliteUsageRecorder::new(directory.path().join("usage.sqlite3")).unwrap();
        Self {
            _directory: directory,
            recorder,
            recorded: 0,
        }
    }

    /// Records `requests`, each with its own token count, every third past
    /// the long-context threshold and every fifth with a reported cost. Each
    /// is dated before the one recorded before it.
    fn record(&mut self, requests: &[Request<'_>]) {
        for (session, parent, provider, model) in requests {
            self.recorded += 1;
            let n = self.recorded;
            let mut event = UsageEvent::new(
                *provider,
                *model,
                "agent",
                RequestOutcome::Completed,
                ModelUsage {
                    input_tokens: Some(1_001 * n + if n.is_multiple_of(3) { 200_000 } else { 0 }),
                    output_tokens: Some(n),
                    cache_read_tokens: n.is_multiple_of(2).then_some(7 * n),
                    cost_usd_micros: n.is_multiple_of(5).then_some(n),
                    ..ModelUsage::default()
                },
            );
            event.occurred_at_ms = 1_000_000 - n as i64;
            event.session_id = session.map(str::to_owned);
            event.parent_session_id = parent.map(str::to_owned);
            self.recorder.record(&event).unwrap();
        }
    }
}

/// Asserts that `spends` has the totals a first read of the ledger gives.
fn assert_as_counted_afresh(
    spends: &SessionSpends,
    path: &Path,
    price: fn(&str, &str) -> RoutePricing,
    step: &str,
) {
    for id in ["main", "child", "grandchild", "other", "unknown"] {
        assert_eq!(
            spends.read(path, id, price).unwrap(),
            SessionSpends::default().read(path, id, price).unwrap(),
            "{id} after {step}"
        );
    }
}

// Covers: a total kept up from new rows drifts from the ledger's: a child's
// rows from before it was known or without its parent, a route that reprices
// earlier rows, a changed catalog price, rows dated out of order, or a
// replaced ledger file.
// Owner: usage report
#[test]
fn a_kept_total_is_what_a_first_read_counts() {
    let main = Some("main");
    let child = Some("child");
    let steps: &[(&str, &[Request<'_>])] = &[
        ("its first request", &[(main, None, "xai", "grok")]),
        ("more on a known route", &[(main, None, "xai", "grok"); 5]),
        (
            "a session not known as a child yet",
            &[(child, None, "xai", "grok"); 4],
        ),
        (
            "that session naming its parent, twice, among others",
            &[
                (child, None, "xai", "grok"),
                (child, main, "xai", "grok"),
                (main, None, "xai", "grok"),
                (child, main, "xai", "grok"),
                (child, None, "xai", "grok"),
            ],
        ),
        (
            "a known child not naming its parent",
            &[(child, None, "xai", "grok"); 3],
        ),
        (
            "a child of the child, and of itself",
            &[
                (Some("grandchild"), child, "xai", "grok"),
                (Some("grandchild"), Some("grandchild"), "xai", "grok"),
                (child, None, "xai", "grok"),
            ],
        ),
        (
            "a child on a route of its own",
            &[
                (Some("second"), None, "anthropic", "opus"),
                (Some("second"), main, "anthropic", "opus"),
            ],
        ),
        (
            "a route that borrows",
            &[(main, None, "proxy", "anthropic/opus"); 4],
        ),
        (
            "a route the borrowers borrow from instead",
            &[(main, None, "aardvark", "opus"); 2],
        ),
        (
            "local, unpriced and foreign requests",
            &[
                (main, None, "ollama", "qwen"),
                (main, None, "proxy", "mystery"),
                (Some("other"), None, "xai", "grok"),
                (None, main, "xai", "grok"),
                (None, None, "xai", "grok"),
            ],
        ),
        (
            "all of them again",
            &[
                (main, None, "proxy", "anthropic/opus"),
                (main, None, "ollama", "qwen"),
                (Some("second"), None, "anthropic", "opus"),
                (Some("other"), main, "xai", "grok"),
                (Some("other"), child, "xai", "grok"),
            ],
        ),
    ];
    let mut ledger = Ledger::new();
    let path = ledger.recorder.path().to_owned();
    let spends = SessionSpends::default();
    assert_as_counted_afresh(&spends, &path, pricing, "nothing");
    for (step, requests) in steps {
        ledger.record(requests);
        assert_as_counted_afresh(&spends, &path, pricing, step);
    }

    let priced_late = |provider: &str, model: &str| match (provider, model) {
        ("proxy", "anthropic/opus") => catalog(3_000_000),
        _ => pricing(provider, model),
    };
    assert_as_counted_afresh(&spends, &path, priced_late, "a borrower's own price");
    let raised = |provider: &str, model: &str| match pricing(provider, model) {
        RoutePricing::Catalog(_) => catalog(9_000_000),
        own => own,
    };
    assert_as_counted_afresh(&spends, &path, raised, "a price change");

    let mut other = Ledger::new();
    for (_, requests) in steps.iter().rev() {
        other.record(requests);
    }
    other.record(&[(main, None, "xai", "grok")]);
    let replacement = other.recorder.path().to_owned();
    assert_as_counted_afresh(&spends, &replacement, pricing, "a replaced ledger");
}

// Covers: a step rereads what its session already counted, so steps slow down
// as the session grows.
// Owner: usage report
#[test]
fn a_step_reads_only_what_was_recorded_since() {
    let mut ledger = Ledger::new();
    let requests: &[Request<'_>] = &[
        (Some("main"), None, "xai", "grok"),
        (Some("child"), Some("main"), "xai", "grok"),
    ];
    ledger.record(requests);
    let path = ledger.recorder.path().to_owned();
    let spends = SessionSpends::default();
    let before = spends.read(&path, "main", pricing).unwrap();

    // Rows never change, so a total that shows this one read it again.
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE usage_events SET input_tokens = 0", [])
        .unwrap();
    ledger.record(&requests[..1]);
    let after = spends.read(&path, "main", pricing).unwrap();
    assert_eq!(
        (after.spend.requests, after.spend.tokens),
        (3, before.spend.tokens + 200_000 + 3 * 1_001 + 3)
    );
}
