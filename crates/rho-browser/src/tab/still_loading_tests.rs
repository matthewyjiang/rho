//! For how long nothing that can bring text has been open.

use super::*;
use crate::capture::Resource;
use pretty_assertions::assert_eq;

// Covers: an unfinished page taken for quiet, and returned early: while a data
// request is open, after one came and went between two looks, while requests
// may be missing from what capture knows, or without capture.
// Owner: page readiness
#[test]
fn a_page_is_quiet_only_while_nothing_that_brings_text_is_or_was_open() {
    let under_way = |open: &[Resource], newest: u64, misses_some| UnderWay {
        open: open
            .iter()
            .map(|&resource| OpenRequest {
                resource,
                url: String::new(),
            })
            .collect(),
        newest_text: Some(RequestId(newest)),
        misses_some,
    };
    let pictures = [Resource::Image, Resource::Font];
    // A look each second, and for how many the page has been quiet by then.
    let looks = [
        (
            "pictures only",
            Some(under_way(&pictures, 1, false)),
            Some(0),
        ),
        ("still", Some(under_way(&pictures, 1, false)), Some(1)),
        (
            "one came and went",
            Some(under_way(&pictures, 2, false)),
            Some(0),
        ),
        ("quiet again", Some(under_way(&pictures, 2, false)), Some(1)),
        ("data", Some(under_way(&[Resource::Data], 3, false)), None),
        ("it came", Some(under_way(&pictures, 3, false)), Some(0)),
        (
            "some may be missing",
            Some(under_way(&pictures, 3, true)),
            None,
        ),
        ("no capture", None, None),
    ];
    let start = Instant::now();
    let mut seen = Seen::new(start);
    for (second, (name, under_way, expected)) in (0..).zip(looks) {
        let quiet = seen.quiet(under_way.as_ref(), start + Duration::from_secs(second));
        assert_eq!(quiet, expected.map(Duration::from_secs), "{name}");
    }
}
