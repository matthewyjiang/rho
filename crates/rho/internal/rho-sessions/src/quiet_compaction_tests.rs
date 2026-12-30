use std::time::{Duration, Instant};

use pretty_assertions::assert_eq;
use rho_providers::model::{models_dev::ModelCost, ModelMetadata};

use super::{quiet_step, CachedPrefix, QuietStep};

/// Prices in USD micros per million tokens.
fn priced(input: u64, output: u64, read: Option<u64>, write: Option<u64>) -> Option<ModelMetadata> {
    let mut metadata = ModelMetadata::default();
    metadata.cost_default = Some(ModelCost {
        input_micros_per_m: Some(input),
        output_micros_per_m: Some(output),
        cache_read_micros_per_m: read,
        cache_write_micros_per_m: write,
    });
    Some(metadata)
}

// Covers: a quiet session is compacted only in the last 30 seconds of a cache
// still alive, never where the lifetime is only assumed or shorter than
// asked for, and only when that costs less than writing the conversation to
// the cache again, which unknown prices never show.
// Owner: quiet compaction decision
#[test]
fn a_quiet_compaction_runs_in_time_and_only_when_it_saves_money() {
    let read_at = Instant::now();
    let opus = || priced(5_000_000, 25_000_000, Some(500_000), Some(6_250_000));
    let no_premium = || priced(5_000_000, 25_000_000, Some(500_000), None);
    let no_discount = || priced(5_000_000, 25_000_000, Some(5_000_000), None);
    let unpriced_reads = || priced(5_000_000, 25_000_000, None, None);
    let look_again = QuietStep::LookAgain(read_at + Duration::from_secs(270));
    let (compact, leave) = (QuietStep::Compact, QuietStep::Leave);
    // (name, seconds since the last request, known cache lifetime in seconds,
    // tokens it left cached, prices, expected)
    let cases = [
        ("early", 269, Some(300), Some(100_000), opus(), look_again),
        ("due", 270, Some(300), Some(100_000), opus(), compact),
        ("cold", 300, Some(300), Some(100_000), opus(), leave),
        (
            "short lifetime",
            269,
            Some(299),
            Some(100_000),
            opus(),
            leave,
        ),
        ("assumed lifetime", 270, None, Some(100_000), opus(), leave),
        ("nothing new", 270, Some(300), None, opus(), leave),
        ("no cache reported", 270, Some(300), Some(0), opus(), leave),
        (
            "below break-even",
            270,
            Some(300),
            Some(45_000),
            opus(),
            leave,
        ),
        (
            "above break-even",
            270,
            Some(300),
            Some(46_000),
            opus(),
            compact,
        ),
        (
            "no premium, below",
            270,
            Some(300),
            Some(49_000),
            no_premium(),
            leave,
        ),
        (
            "no premium, above",
            270,
            Some(300),
            Some(51_000),
            no_premium(),
            compact,
        ),
        (
            "no discount",
            270,
            Some(300),
            Some(1_000_000),
            no_discount(),
            leave,
        ),
        (
            "unpriced",
            270,
            Some(300),
            Some(1_000_000),
            unpriced_reads(),
            leave,
        ),
        (
            "no catalog row",
            270,
            Some(300),
            Some(1_000_000),
            None,
            leave,
        ),
    ];
    for (name, elapsed, lifetime, tokens, metadata, expected) in cases {
        let step = quiet_step(
            read_at + Duration::from_secs(elapsed),
            tokens.map(|tokens| CachedPrefix { read_at, tokens }),
            lifetime.map(Duration::from_secs),
            /*shortest*/ Duration::from_secs(300),
            metadata.as_ref(),
        );
        assert_eq!(step, expected, "{name}");
    }
}
