use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const LOW: &str = "00000000-0000-4000-8000-000000000000";
const HIGH: &str = "ffffffff-ffff-4fff-bfff-ffffffffffff";

fn place(digits: &str) -> Place {
    serde_json::from_value(json!(digits)).expect("a place")
}

/// Checks that `Place::between` finds what a daemon takes and what stays
/// between for every id.
fn check_between(after: Option<&Place>, before: Option<&Place>) -> Place {
    let found = [LOW, HIGH].map(|id| Place::between(after, before, id).expect("room"));
    for found in &found {
        assert!(
            after.is_none_or(|after| after < found) && before.is_none_or(|before| found < before),
            "{after:?} < {found:?} < {before:?}"
        );
        assert_eq!(&place(found.as_str()), found);
    }
    assert!(found[0] < found[1], "two rows in one gap tie: {found:?}");
    let [_, found] = found;
    found
}

// Covers: a row that can't be dropped between two others, or lands past one
// of them: next to a time that ends in 0, between two that differ only in
// their last digit, before a fraction that starts with zeros, and past the
// ends, also where the seconds run out.
// Owner: protocol places.
#[test]
fn there_is_always_a_place_between_two() {
    let neighbours = [
        "0000000000000001",
        "00000000001",
        "0000000001",
        "1792133979",
        "1792133980",
        "179213398000001",
        "17921339801",
        "1792133980999",
        "1792133981",
        "17921339811",
        "1792133990",
        "9999999999",
        "99999999999",
    ]
    .map(place);
    check_between(None, neighbours.first());
    for (ix, after) in neighbours.iter().enumerate() {
        check_between(Some(after), None);
        for before in &neighbours[ix + 1..] {
            check_between(Some(after), Some(before));
        }
        assert_eq!(Place::between(Some(after), Some(after), LOW), None);
    }
}

// Covers: a gap that fills up, or places that grow by the digits of each
// row's id. Whichever side the next row goes to, hundreds of drops into one
// gap stay far under the limit.
// Owner: protocol places.
#[test]
fn hundreds_of_drops_into_one_gap_keep_fitting() {
    // Each drop goes just before or just after the last one, in turns.
    for turns in [&[true][..], &[false], &[true, false], &[true, true, false]] {
        let (mut after, mut before) = (place("1792133980"), place("1792133981"));
        for &goes_before in turns.iter().cycle().take(500) {
            let dropped = check_between(Some(&after), Some(&before));
            assert!(dropped.as_str().len() < PLACE_MAX_DIGITS / 2, "{turns:?}");
            if goes_before {
                before = dropped;
            } else {
                after = dropped;
            }
        }
    }
}

// Covers: digits that leave no room next to them, or that don't compare as
// text, saved as a place; and a place too long refused without the limit and
// the length asked for.
// Owner: protocol places.
#[test]
fn digits_that_are_no_place_are_refused() {
    let read = |digits: &str| {
        serde_json::from_value::<Place>(json!(digits)).map_err(|error| error.to_string())
    };
    let malformed = Err(PlaceError::Malformed.to_string());
    for digits in [
        "",
        "179213398",
        "17921339850",
        "1792133980.5",
        "-792133980",
        "0000000000",
    ] {
        assert_eq!(read(digits), malformed, "{digits}");
    }
    let long = |digits| "1".repeat(digits);
    assert!(read(&long(PLACE_MAX_DIGITS)).is_ok());
    assert_eq!(
        read(&long(PLACE_MAX_DIGITS + 1)),
        Err("a place has at most 1024 digits, not 1025".to_owned())
    );
}
