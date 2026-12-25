use pretty_assertions::assert_eq;
use rho_protocol::TokenUsage;
use rho_providers::model::ModelUsage;

use super::{join_tokens, request_tokens};

/// `[input, output, cache read, cache write, cache prompt]`.
fn counts(tokens: TokenUsage) -> [Option<u64>; 5] {
    [
        tokens.input_tokens,
        tokens.output_tokens,
        tokens.cache_read_tokens,
        tokens.cache_write_tokens,
        tokens.cache_prompt_tokens,
    ]
}

// Covers: a request's cached prompt tokens counted twice or its prompt lost,
// for a provider that reports them apart, one that includes them in the
// prompt, and one that reports no cache; and a hit rate the last of those
// lowers, or gives a session it is alone in.
// Owner: session token counts
#[test]
fn cached_tokens_count_once_and_only_reported_ones_make_the_hit_rate() {
    let split = ModelUsage {
        input_tokens: Some(100),
        output_tokens: Some(10),
        cache_read_tokens: Some(600),
        cache_write_tokens: Some(300),
        total_tokens: Some(1_010),
        ..ModelUsage::default()
    };
    let missed = ModelUsage {
        input_tokens: Some(1_000),
        output_tokens: Some(10),
        cache_read_tokens: Some(0),
        ..ModelUsage::default()
    };
    let unsplit = ModelUsage {
        output_tokens: Some(10),
        total_tokens: Some(5_010),
        ..ModelUsage::default()
    };
    let cases: [(&[&ModelUsage], _, _); 6] = [
        (&[], [None; 5], None),
        (
            &[&split],
            [Some(100), Some(10), Some(600), Some(300), Some(1_000)],
            Some(60.0),
        ),
        (
            &[&missed],
            [Some(1_000), Some(10), Some(0), None, Some(1_000)],
            Some(0.0),
        ),
        (&[&unsplit], [Some(5_000), Some(10), None, None, None], None),
        (
            &[&split, &unsplit],
            [Some(5_100), Some(20), Some(600), Some(300), Some(1_000)],
            Some(60.0),
        ),
        (
            &[&unsplit, &split, &missed],
            [Some(6_100), Some(30), Some(600), Some(300), Some(2_000)],
            Some(30.0),
        ),
    ];
    for (requests, expected, hit) in cases {
        let tokens = requests
            .iter()
            .map(|usage| request_tokens(usage))
            .fold(TokenUsage::default(), |total, request| {
                join_tokens(total, request, u64::saturating_add)
            });
        assert_eq!(
            (counts(tokens), tokens.cache_hit_percent()),
            (expected, hit),
            "{requests:?}"
        );
    }
}
