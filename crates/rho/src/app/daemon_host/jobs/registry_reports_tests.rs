use std::path::PathBuf;

use pretty_assertions::assert_eq;
use rho_protocol::AnswerStop;
use tempfile::TempDir;

use super::super::{Delivered, JobRegistry, StarterNotice, WordChange, WorkLeft};
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobStore, TurnEnd, TurnRecord};
use rho_sessions::{
    app::{
        session_address::Addressed,
        starter_report::{Report, ReportKind},
    },
    caller_context::CallerContext,
};

/// One thing that happens to a reporting session's job.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// A turn starts and ends, having made these reports.
    Turn(&'static [&'static str]),
    /// The conversation moves to another point of its tree.
    ConversationMoved,
    /// The daemon ends and another opens the job.
    Restart,
    /// The oldest report kept is delivered.
    Deliver,
}

// Covers: the reports a session made stay on its job, in order, each with
// its own text and kind, through its later turns, a move of its
// conversation and a daemon restart, until each is delivered. A miss
// forgets a report its starter never read, or tells it a later turn's text.
// Owner: daemon job registry, the reports a starter has yet to take.
#[test]
fn a_report_is_kept_until_it_is_delivered_whatever_its_session_does_next() {
    use Step::{ConversationMoved, Deliver, Restart, Turn};
    let cases: [(&[Step], &[&str]); 5] = [
        (&[Turn(&["one"]), Turn(&[]), Restart], &["one"]),
        (&[Turn(&["one"]), ConversationMoved, Restart], &["one"]),
        (
            &[Turn(&["one", "two"]), Restart, Turn(&["three"])],
            &["one", "two", "three"],
        ),
        (
            &[Turn(&["one"]), Turn(&["two"]), Deliver, Restart],
            &["two"],
        ),
        (&[Turn(&["one"]), Deliver, Turn(&[]), Restart], &[]),
    ];
    for (steps, expected) in cases {
        let home = TempDir::new().unwrap();
        let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
        let starter = Addressed::Here(rho_sdk::SessionId::new());
        let job = JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        );
        let id = job.id.clone();
        let mut registry = open();
        registry.register(job).unwrap();
        for step in steps {
            match step {
                Turn(reports) => {
                    let turn = TurnRecord::starting(/*key*/ None);
                    registry.start_turn(&id, turn, CallerContext::ROOT).unwrap();
                    let reports = reports.iter().map(|text| {
                        Report::new(
                            ReportKind::NeedsDecision,
                            (*text).to_owned(),
                            AnswerStop::EndTurn,
                        )
                    });
                    registry.keep_reports(&id, &starter, reports.collect());
                    registry
                        .end_turn(
                            &id,
                            TurnEnd::Completed,
                            /*outcome*/ None,
                            StarterNotice::Nothing,
                            WordChange::Reported,
                            WorkLeft::Nothing,
                        )
                        .unwrap();
                }
                ConversationMoved => {
                    registry.conversation_moved(&id).unwrap();
                }
                Restart => {
                    drop(registry);
                    registry = open();
                }
                Deliver => {
                    let oldest = registry.untold_reports(&id, &starter).remove(0);
                    registry.delivered(&id, &Delivered::Report(oldest.report.id));
                }
            }
        }

        let kept = |reports: Vec<super::UntoldReport>| -> Vec<(ReportKind, String)> {
            reports
                .into_iter()
                .map(|untold| (untold.report.kind, untold.report.text))
                .collect()
        };
        let expected: Vec<_> = expected
            .iter()
            .map(|text| (ReportKind::NeedsDecision, (*text).to_owned()))
            .collect();
        let other = Addressed::Here(rho_sdk::SessionId::new());
        assert_eq!(
            (
                kept(registry.untold_reports(&id, &starter)),
                kept(registry.untold_reports(&id, &other)),
            ),
            (expected, Vec::new()),
            "{steps:?}"
        );
    }
}
