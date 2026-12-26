use super::PageSite;
use crate::cdp::page::Frame;
use pretty_assertions::assert_eq;

fn shown(url: &str, parent: Option<&str>) -> Frame {
    Frame {
        id: "frame".into(),
        loader_id: "loader".into(),
        url: url.into(),
        parent_id: parent.map(Into::into),
        unreachable_url: None,
    }
}

// Covers: only a frame that is certain to be from another site says that the
// browser runs without site isolation. Otherwise the log warns of a browser
// that has it, or never of one that has not.
// Owner: capture
#[test]
fn only_a_frame_of_another_site_tells_of_no_isolation() {
    let page = "https://news.example.com/";
    let cases = [
        (page, "https://ads.example.net/a", true),
        (page, "https://example.org/", true),
        (page, "http://127.0.0.2/", true),
        (page, "https://static.example.com/", false),
        (page, "https://example.com./", false),
        (page, "about:blank", false),
        (page, "chrome-error://chromewebdata/", false),
        ("about:blank", "https://example.com/", false),
        // Two sites, but the suffix is all that the last labels show.
        ("https://one.co.uk/", "https://two.co.uk/", false),
    ];
    for (page, frame, expected) in cases {
        let mut site = PageSite::default();
        site.shares_with(&shown(page, None));
        let shares = site.shares_with(&shown(frame, Some("page")));
        assert_eq!(shares, expected, "{frame} in {page}");
    }
}
