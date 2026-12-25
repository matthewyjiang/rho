//! Which looks at a page still loading end the wait for it.

use super::*;
use pretty_assertions::assert_eq;

const SHORT: Duration = Duration::from_secs(1);
const LONG: Duration = Duration::from_secs(20);

/// An article whose pictures never come.
const ARTICLE: Look = Look {
    is_drawn: true,
    content: 3800,
    page_steady: LONG,
    text: 4000,
    text_steady: LONG,
    quiet: Some(LONG),
};

/// A sign-in form or a "Sold out" page whose pictures never come.
const SHORT_PAGE: Look = Look {
    text: 150,
    content: 30,
    ..ARTICLE
};

// Covers: the wait ends once the text is there, and never on a page that is
// not drawn, still grows, or has little text while something open may bring
// more.
// Owner: page readiness
#[test]
fn a_wait_ends_early_only_once_the_text_is_there() {
    use Verdict::{Return, Wait};
    let cases = [
        ("article", ARTICLE, Return),
        (
            "article, a script or poll stays open",
            Look {
                quiet: None,
                ..ARTICLE
            },
            Return,
        ),
        (
            "article that still grows",
            Look {
                page_steady: SHORT,
                text_steady: SHORT,
                ..ARTICLE
            },
            Wait,
        ),
        (
            "article not parsed to its end, or not drawn",
            Look {
                is_drawn: false,
                ..ARTICLE
            },
            Wait,
        ),
        ("short page", SHORT_PAGE, Return),
        (
            "short page or shell, a request stays open",
            Look {
                quiet: None,
                ..SHORT_PAGE
            },
            Wait,
        ),
        (
            "shell between two requests",
            Look {
                quiet: Some(SHORT),
                ..SHORT_PAGE
            },
            Wait,
        ),
        (
            "short page that still changes",
            Look {
                page_steady: SHORT,
                text_steady: SHORT,
                ..SHORT_PAGE
            },
            Wait,
        ),
        (
            "shell with a long menu, its request open",
            Look {
                text: 4000,
                quiet: None,
                ..SHORT_PAGE
            },
            Wait,
        ),
        (
            "short page around a frame that still fills",
            Look {
                text_steady: SHORT,
                ..SHORT_PAGE
            },
            Wait,
        ),
        (
            "article around a frame that turns its text",
            Look {
                text_steady: SHORT,
                ..ARTICLE
            },
            Return,
        ),
        (
            "shell with no text",
            Look {
                text: 0,
                content: 0,
                ..ARTICLE
            },
            Wait,
        ),
    ];
    for (name, look, expected) in cases {
        assert_eq!(verdict(look), expected, "{name}");
    }
}
