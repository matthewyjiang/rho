use super::*;
use pretty_assertions::assert_eq;

// Covers: an exception in a popup shown twice, as its window runs the page
// script twice, or two alike in one document, after a
// reload or in two frames shown once.
// Owner: capture store
#[test]
fn a_report_counts_once_for_a_window() {
    let report = |run: f64, time: f64, document: &str, message: &str| Report {
        run,
        time,
        kind: ReportKind::Exception,
        document: document.to_owned(),
        message: Some(message.to_owned()),
        at: None,
    };
    let reports = [
        (report(0.1, 5.0, "/a", "x"), true),
        (report(0.2, 5.0, "/a", "x"), false),
        (report(0.1, 6.0, "/a", "x"), true),
        (report(0.2, 6.0, "/a", "x"), false),
        (report(0.1, 7.0, "/a", "y"), true),
        (report(0.1, 7.0, "/a", "y"), true),
        (report(0.3, 7.0, "/frame", "y"), true),
        (report(0.4, 8.0, "/frame", "y"), true),
    ];
    let mut last = None;
    for (index, (report, counts)) in reports.iter().enumerate() {
        assert_eq!(report.is_new(&mut last), *counts, "{index}");
    }
}
