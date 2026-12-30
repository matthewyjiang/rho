use pretty_assertions::assert_eq;

use super::*;

// Covers: automatic levels follow the window's size, each step from its
// first token on, while a person's own apply to every window, and a window
// nobody knows starts no compaction.
// Owner: CompactionConfig levels policy
#[test]
fn automatic_levels_follow_the_window_and_own_ones_do_not() {
    let automatic = CompactionConfig::default();
    let own = CompactionConfig {
        levels: CompactionLevels::Own(CompactionPercents {
            threshold: 40,
            target: 6,
        }),
        ..CompactionConfig::default()
    };
    let tokens = |config: &CompactionConfig, window| {
        (
            config.threshold_tokens(window),
            config.target_tokens(window),
        )
    };
    let cases = [
        (0, (None, 0), (None, 0)),
        (99_999, (Some(85_000), 50_000), (Some(40_000), 6_000)),
        (100_000, (Some(60_000), 15_000), (Some(40_000), 6_000)),
        (449_999, (Some(270_000), 67_500), (Some(180_000), 27_000)),
        (450_000, (Some(180_000), 27_000), (Some(180_000), 27_000)),
    ];
    for (window, by_window, everywhere) in cases {
        assert_eq!(tokens(&automatic, window), by_window, "{window}");
        assert_eq!(tokens(&own, window), everywhere, "{window}");
    }
}
