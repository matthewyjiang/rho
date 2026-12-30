use pretty_assertions::assert_eq;

use super::{section, snippet};
use crate::app::pull_requests::{
    model::{PrId, RepoId},
    state::{Change, CheckRef, End, Failure, Gate, News, Remark},
};

fn news(number: u32, changes: Vec<Change>, end: Option<End>) -> News {
    News {
        seq: 0,
        pr: PrId {
            repo: RepoId {
                host: "github.com".into(),
                owner: "acme".into(),
                name: "widgets".into(),
            },
            number,
        },
        url: format!("https://github.com/acme/widgets/pull/{number}"),
        head: Some("1a2b3c4d5e6f".into()),
        changes,
        end,
        at: 0,
        pushed: false,
        pushed_elsewhere: false,
        checks: None,
    }
}

fn failed(name: &str) -> CheckRef {
    CheckRef {
        name: name.into(),
        url: None,
        failure: Failure::Failed,
    }
}

fn remark(body: &str) -> Remark {
    Remark {
        author: "alice".into(),
        association: Some("MEMBER".into()),
        path: Some("src/lib.rs".into()),
        body: body.into(),
        verdict: None,
        url: "https://github.com/acme/widgets/pull/12#discussion_r1".into(),
        at: 0,
        restricted: false,
    }
}

// Covers: people who aren't the user being told of a comment that not everyone
// who can read the page sees, or why the forge refused the user's sign-in
// Owner: pull request news
#[test]
fn others_hear_no_internal_comment_nor_what_the_forge_said() {
    let internal = || Remark {
        restricted: true,
        ..remark("the secret plan")
    };
    let remarks = |remarks| vec![Change::Remarks { remarks }];
    let mixed = news(12, remarks(vec![internal(), remark("looks good")]), None);
    let shown = news(12, remarks(vec![remark("looks good")]), None);
    assert_eq!(mixed.for_others(), Some(shown));
    assert_eq!(news(12, remarks(vec![internal()]), None).for_others(), None);

    let unread = news(12, Vec::new(), Some(End::Unreadable("bad token".into())));
    let told = section(&unread.for_others().unwrap(), /*may_watch*/ true);
    assert!(!told.contains("bad token"), "{told}");
}

impl News {
    pub(crate) fn ended_cases() -> [[News; 1]; 3] {
        let ends = [
            End::Closed,
            End::CommentLoop,
            End::Unreadable("not found".into()),
        ];
        ends.map(|end| [news(12, vec![], Some(end))])
    }

    pub(crate) fn many_updates() -> Vec<News> {
        (1..=60)
            .map(|number| {
                let remarks = (0..12).map(|_| remark(&"🦀 word ".repeat(80))).collect();
                news(number, vec![Change::Remarks { remarks }], None)
            })
            .collect()
    }

    pub(in crate::app) fn notification_cases() -> Vec<(&'static str, News)> {
        let remarks = || Change::Remarks {
            remarks: vec![remark("looks good")],
        };
        let merged = End::Merged {
            by: Some("bob".into()),
            commit: None,
            base: "main".into(),
        };
        vec![
            (
                "checks failed",
                news(
                    12,
                    vec![Change::ChecksFailed {
                        failed: vec![failed("ci")],
                    }],
                    None,
                ),
            ),
            (
                "checks passed",
                news(
                    12,
                    vec![Change::ChecksPassed {
                        count: 3,
                        gate: Gate::All,
                    }],
                    None,
                ),
            ),
            (
                "owed checks finished, one failing",
                news(
                    12,
                    vec![Change::ChecksFinished {
                        passed: 2,
                        failing: vec![failed("lint")],
                    }],
                    None,
                ),
            ),
            ("remarks", news(12, vec![remarks()], None)),
            (
                "remarks with a conflict",
                news(12, vec![remarks(), Change::Conflicting], None),
            ),
            ("merged", news(12, vec![], Some(merged.clone()))),
            (
                "merged with remarks",
                news(12, vec![remarks()], Some(merged)),
            ),
            ("closed", news(12, vec![], Some(End::Closed))),
            (
                "comment loop",
                news(12, vec![remarks()], Some(End::CommentLoop)),
            ),
            (
                "unreadable",
                news(12, vec![], Some(End::Unreadable("Not Found".into()))),
            ),
            (
                "pushed",
                News {
                    pushed: true,
                    ..news(12, vec![], None)
                },
            ),
            (
                "pushed with checks failed",
                News {
                    pushed: true,
                    ..news(
                        12,
                        vec![Change::ChecksFailed {
                            failed: vec![failed("ci")],
                        }],
                        None,
                    )
                },
            ),
        ]
    }

    pub(in crate::app) fn unreadable(refusal: &str) -> News {
        news(12, vec![], Some(End::Unreadable(refusal.into())))
    }
}

// Covers: quoted comments lose rendered HTML but keep code as written.
// Owner: news rendering (port of t3's snippet).
#[test]
fn snippets_drop_markup_outside_code() {
    let cases: Vec<(String, String)> = [
        (
            "<!-- bot state -->Looks <b>good</b> to me",
            "Looks good to me",
        ),
        (
            "<details><summary>Log</summary>\n\nbad\n</details>",
            "Log bad",
        ),
        (
            "use `<b>` and <a href=\"x>y\">a link</a>",
            "use `<b>` and a link",
        ),
        ("```\n<div>raw</div>\n```", "``` <div>raw</div> ```"),
        (
            "returns Vec<code> and Promise<T>",
            "returns Vec<code> and Promise<T>",
        ),
        ("a\n\n    <b>indented</b>", "a <b>indented</b>"),
        // A bot review's opening: quote marker, bold, a commit link.
        (
            "> ✅ No new issues found. **Reviewed changes** Reviewed [dbf19a9](https://github.com/o/r/commit/dbf19a9e).",
            "✅ No new issues found. Reviewed changes Reviewed dbf19a9.",
        ),
        ("## Summary\n![shot](https://x/y.png) see [docs]", "Summary shot see [docs]"),
    ]
    .into_iter()
    .map(|(body, want)| (body.to_owned(), want.to_owned()))
    // 299 characters, cut to 197 and an ellipsis.
    .chain([(
        "word ".repeat(60),
        format!("{}...", &"word ".repeat(40)[..197]),
    )])
    .collect();
    let snippets: Vec<(String, String)> = cases
        .iter()
        .map(|(body, _)| (body.clone(), snippet(body)))
        .collect();
    assert_eq!(snippets, cases);
}
