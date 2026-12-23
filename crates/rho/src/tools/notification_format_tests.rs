use pretty_assertions::assert_eq;
use rho_sdk::TRUNCATION_MARKER;

use super::notification_format::{
    bounded_notification, join_budgeted_sections, Excerpt, MODEL_NOTIFICATION_BYTES,
};

// Covers: a truncated notification body must still tell the model sections were omitted
// Owner: notification format
#[test]
fn join_budgeted_sections_reserves_omission_marker() {
    let body = join_budgeted_sections(["aaaa", "bbbb", "cccc"], "\n", 10, |remaining| {
        format!("...{remaining}")
    });
    assert_eq!(body, "aaaa\n...2");
}

/// The notification that quotes each of `texts`, named by its place.
fn quoting(texts: &[String]) -> String {
    bounded_notification(
        "header\n",
        "\nfooter",
        (0..texts.len()).map(|name| format!("summary {name}")),
        |remaining| format!("{remaining} more"),
        "\nexcerpts:",
        texts
            .iter()
            .enumerate()
            .map(|(name, text)| Excerpt {
                label: format!("\n{name}:\n<<"),
                text,
                close: ">>".into(),
            })
            .collect(),
    )
}

// Covers: results too long for one notification share it: a short one shows
// whole after a long one, long ones are each cut with a mark, and the last
// of more than fit are counted. Every summary still shows and every excerpt
// that starts also closes. Otherwise one long result hides what another
// said or how it ended, the wake overflows its budget, or an open fence
// swallows the footer.
// Owner: notification format
#[test]
fn long_excerpts_share_the_notification_budget() {
    let long = || "x".repeat(MODEL_NOTIFICATION_BYTES);
    // (texts, those quoted, those quoted whole, whether the rest are counted)
    let cases = [
        (vec![long()], 1, 0, false),
        (vec![long(), "which way?".to_owned()], 2, 1, false),
        (vec![long(), long(), long()], 3, 0, false),
        ((0..200).map(|_| long()).collect(), 27, 0, true),
    ];
    for (texts, quoted, whole, counted) in cases {
        let model = quoting(&texts);
        let excerpts: Vec<&str> = model
            .split("<<")
            .skip(1)
            .filter_map(|rest| rest.split_once(">>"))
            .map(|(text, _)| text)
            .collect();
        let cut = excerpts
            .iter()
            .filter(|text| text.ends_with(TRUNCATION_MARKER))
            .count();
        let summaries = model.lines().filter(|line| line.starts_with("summary "));

        assert_eq!(
            (
                excerpts.len(),
                excerpts.len() - cut,
                model.contains("more not quoted"),
                summaries.count(),
                model.len() <= MODEL_NOTIFICATION_BYTES,
                model.ends_with("\nfooter"),
            ),
            (quoted, whole, counted, texts.len(), true, true),
            "{} texts, {} bytes",
            texts.len(),
            model.len()
        );
    }
}
