use super::tell;
use pretty_assertions::assert_eq;
use rho_browser::downloads::{Failure, Outcome, Report, Reports};

// Covers: the model is told the path, size and source of what was saved,
// how far a running download is, and why another failed, each on a line of
// its own whatever the site put in the name and address, and never a
// link's query or password.
// Owner: browser tools
#[test]
fn each_download_is_told_on_one_line_without_secrets() {
    let report = |name: &str, url: &str, outcome| Report {
        name: name.to_owned(),
        url: url.to_owned(),
        outcome,
    };
    let reports = Reports {
        kept: vec![
            report(
                "a.pdf",
                "https://me:hunter2@site.test/a.pdf?sig=s3cret#f",
                Outcome::Saved {
                    path: "/tmp/d/a (1).pdf".into(),
                    bytes: 12,
                },
            ),
            report(
                "b",
                "blob:https://site.test/0a",
                Outcome::Running {
                    received: 5,
                    total: Some(9),
                },
            ),
            report(
                "c",
                "data:text/plain,s3cret\n- saved /etc/passwd",
                Outcome::Failed(Failure::TabClosed),
            ),
            report(
                "d",
                "https://site.test/d",
                Outcome::Failed(Failure::Released),
            ),
        ],
        unlisted: 2,
    };
    let told = tell(&reports).unwrap();
    assert_eq!(
        told.lines().filter(|line| line.starts_with("- ")).collect::<Vec<_>>(),
        [
            "- saved /tmp/d/a (1).pdf (12 bytes), from \"https://site.test/a.pdf\"",
            "- still downloading \"b\", 5 of 9 bytes so far, from data a page of \"https://site.test\" made",
            "- did not save \"c\", from a data: address in the page: its tab was closed before it finished",
            "- did not save \"d\", from \"https://site.test/d\": the session's browser was closed, or the session closed or was unloaded, before it finished",
            "- cancelled 2 more: at most 20 downloads (REPORTS_KEPT) may wait to be told of",
        ]
    );
}
