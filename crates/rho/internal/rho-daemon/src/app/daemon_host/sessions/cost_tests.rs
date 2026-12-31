use pretty_assertions::assert_eq;

use rho_sdk::model::ModelUsage;

use super::{usd_micros, Spend, TurnCost};
use rho_sessions::usage::{report::Valuation, session_tokens::request_tokens};

fn turn() -> TurnCost {
    TurnCost::unpriced()
}

/// The run's usage once the provider has billed it `micros` in all, for as
/// many tokens read from its cache and a tenth as many written.
fn billed(micros: u64) -> ModelUsage {
    ModelUsage {
        output_tokens: Some(micros / 10),
        cache_read_tokens: Some(micros),
        cost_usd_micros: Some(micros),
        ..ModelUsage::default()
    }
}

/// What a session spent on requests `billed` at `micros` in all.
fn spent(micros: u64) -> Spend {
    let usage = billed(micros);
    Spend {
        cost_usd_micros: usage.cost_usd_micros,
        tokens: request_tokens(&usage),
    }
}

// Covers: while a response streams, the session costs what the ledger had
// plus what the provider has billed the run since, and its tokens likewise; once the ledger holds a
// finished response, the next one adds only its own.
// Owner: daemon session usage pricing.
#[test]
fn a_streaming_response_adds_to_the_ledger_only_what_it_has_not_recorded() {
    let mut cost = turn();
    cost.read_ledger(spent(5_000_000));
    let first = [
        cost.streaming(&billed(1_000_000)),
        cost.streaming(&billed(2_000_000)),
    ];
    // The first response finished: the ledger has its two dollars.
    cost.read_ledger(spent(7_000_000));
    let second = cost.streaming(&billed(2_500_000));

    assert_eq!(
        (first, second),
        ([spent(6_000_000), spent(7_000_000)], spent(7_500_000))
    );
}

// Covers: a request whose provider reports no cache, streaming after one that
// did, lowers the hit rate as if it had missed the cache.
// Owner: daemon session usage pricing.
#[test]
fn a_streaming_request_without_cache_counts_leaves_the_hit_rate() {
    let run = |total_tokens, output_tokens| ModelUsage {
        output_tokens: Some(output_tokens),
        cache_read_tokens: Some(900),
        total_tokens: Some(total_tokens),
        ..ModelUsage::default()
    };
    let first = run(1_010, 10);
    let mut cost = turn();
    cost.streaming(&first);
    cost.read_ledger(Spend {
        cost_usd_micros: None,
        tokens: request_tokens(&first),
    });
    let second = cost.streaming(&run(2_220, 20)).tokens;

    assert_eq!(
        (second.input_tokens, second.cache_hit_percent()),
        (Some(1_300), Some(90.0))
    );
}

// Covers: a response the provider discards and retries leaves the run's
// usage, but the cost and tokens shown do not fall back while the retry streams;
// the next ledger read settles it.
// Owner: daemon session usage pricing.
#[test]
fn a_discarded_response_does_not_lower_the_streaming_cost() {
    let mut cost = turn();
    cost.read_ledger(spent(5_000_000));
    let streamed = [
        cost.streaming(&billed(2_000_000)),
        // The retry starts over from nothing.
        cost.streaming(&billed(500_000)),
        cost.streaming(&billed(2_500_000)),
    ];
    cost.read_ledger(spent(9_500_000));

    assert_eq!(
        (streamed, cost.streaming(&billed(2_500_000))),
        (
            [spent(7_000_000), spent(7_000_000), spent(7_500_000)],
            spent(9_500_000)
        )
    );
}

// Covers: usage nobody can price adds no cost: a session with no priced
// request still shows none, and one with a cost keeps it.
// Owner: daemon session usage pricing.
#[test]
fn unpriced_streaming_usage_leaves_the_cost_as_the_ledger_had_it() {
    let unpriced = ModelUsage {
        output_tokens: Some(10),
        ..ModelUsage::default()
    };
    let mut cost = turn();
    let none = cost.streaming(&unpriced).cost_usd_micros;
    cost.read_ledger(spent(5_000_000));

    assert_eq!(
        (none, cost.streaming(&unpriced).cost_usd_micros),
        (None, Some(5_000_000))
    );
}

// Covers: usage carries the session's cost in dollars once a request had a
// price, and no cost (never 0) while none has or every request ran
// locally.
// Owner: daemon session usage pricing.
#[test]
fn usage_costs_dollars_once_a_request_had_a_price() {
    let cases = [
        (Valuation::Usd(1_250_000), Some(1_250_000)),
        (Valuation::Local, None),
        (Valuation::Unpriced, None),
    ];
    for (valuation, cost) in cases {
        assert_eq!(usd_micros(valuation), cost, "{valuation:?}");
    }
}
