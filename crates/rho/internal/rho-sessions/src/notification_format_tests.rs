use pretty_assertions::assert_eq;
use rho_sdk::TRUNCATION_MARKER;

use super::notification_format::{bounded_notification, join_budgeted_sections, Excerpt};

// Covers: a truncated notification body must still tell the model sections were omitted
// Owner: notification format
#[test]
fn join_budgeted_sections_reserves_omission_marker() {
    let body = join_budgeted_sections(["aaaa", "bbbb", "cccc"], "\n", 10, |remaining| {
        format!("...{remaining}")
    });
    assert_eq!(body, "aaaa\n...2");
}

/// The notification that quotes each of `texts`, fenced, as a session's
/// output is, the longer the more backticks it holds.
fn quoting(texts: &[String]) -> String {
    bounded_notification(
        "header\n",
        "\nfooter",
        (0..texts.len()).map(|name| format!("summary {name}")),
        |remaining| format!("{remaining} more"),
        "\nexcerpts:",
        texts
            .iter()
            .map(|text| {
                let fence = "`".repeat(text.matches('`').count());
                Excerpt {
                    label: format!("\n<<{fence}"),
                    text,
                    close: format!("{fence}>>"),
                }
            })
            .collect(),
    )
}

// Covers: results too long for one notification share it: a short one shows
// whole wherever it stands among long ones, long ones are each cut with a
// mark, and those that do not fit are counted, as is one whose fence alone
// is too long. The text stays within the budget, shows every summary, and
// closes every excerpt it starts. Otherwise one long result hides what
// another said or how it ended, the wake overflows its budget, or an open
// fence swallows the footer.
// Owner: notification format
#[test]
fn long_excerpts_share_the_notification_budget() {
    let long = || "x".repeat(MODEL_NOTIFICATION_BYTES);
    let short = || "which way?".to_owned();
    let many = |count: usize| (0..count).map(|_| long()).collect::<Vec<_>>();
    // (texts, whether the short one is quoted whole, whether every text is
    // quoted)
    let cases = [
        (many(1), false, true),
        (vec![long(), short()], true, true),
        (many(3), false, true),
        ([many(200), vec![short()]].concat(), true, false),
        (vec!["`".repeat(8_000), short()], true, false),
        (vec!["`".repeat(60_000)], false, false),
    ];
    for (texts, whole, all) in cases {
        let model = quoting(&texts);
        let quoted = model.matches("<<").count();
        let counted = model
            .lines()
            .find_map(|line| line.strip_prefix("... ")?.split_once(' ')?.0.parse().ok())
            .unwrap_or(0);
        let summaries = model.lines().filter(|line| line.starts_with("summary "));

        assert_eq!(
            (
                model.contains("<<which way?>>"),
                counted == 0,
                quoted + counted,
                model.matches(">>").count(),
                model.matches(TRUNCATION_MARKER).count(),
                summaries.count(),
                model.len() <= MODEL_NOTIFICATION_BYTES,
                model.ends_with("\nfooter"),
            ),
            (
                whole,
                all,
                texts.len(),
                quoted,
                quoted - usize::from(whole),
                texts.len(),
                true,
                true,
            ),
            "{} texts, {} bytes",
            texts.len(),
            model.len()
        );
    }
}

use rho_other_agents::context_fence::MODEL_NOTIFICATION_BYTES;
