use pretty_assertions::assert_eq;

use super::*;

// Covers: an age switches unit at the same point in every form, a lone one
// is singular in a sentence, and a clock that runs behind reads as now
// Owner: shared wording of ages
#[test]
fn every_form_switches_units_at_the_same_age() {
    const NOW: u64 = 1_700_000_000;
    for (at, expected) in [
        (NOW + 120, ["now", "just now", "just now"]),
        (NOW - 59, ["now", "just now", "just now"]),
        (NOW - 60, ["1m", "1m ago", "1 minute ago"]),
        (NOW - 3_599, ["59m", "59m ago", "59 minutes ago"]),
        (NOW - 3_600, ["1h", "1h ago", "1 hour ago"]),
        (NOW - 86_399, ["23h", "23h ago", "23 hours ago"]),
        (NOW - 86_400, ["1d", "1d ago", "1 day ago"]),
        (NOW - 864_000, ["10d", "10d ago", "10 days ago"]),
    ] {
        let age = Age::since(at, NOW);
        assert_eq!([age.bare(), age.short(), age.long()], expected, "{at}");
    }
}
