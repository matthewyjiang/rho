use pretty_assertions::assert_eq;
use rho_protocol::{
    display::{
        NotificationCard, NotificationItem, NotificationOutcome, NotificationSubject,
        NotificationTone, NotificationUrgency,
    },
    AnswerStop, InputRequestId, SessionId,
};

use super::{PassedUp, PeerBatch, PeerEvent, PeerInbox, PeerNotice, PeerTurnEnd, Receipt};
use crate::{
    app::{
        boundary_results::BoundaryResults,
        boundary_sources::Reserved,
        mesh::addressed::here,
        starter_report::{Report, ReportKind},
    },
    display_transcript::{DisplayRow, DisplayTranscript},
};

/// The model input and transcript rows a boundary that took `batch`, and
/// nothing else, renders.
fn rendered(batch: &PeerBatch) -> Option<(String, DisplayTranscript)> {
    BoundaryResults {
        notices: &[],
        reserved: &[Reserved::Peers(PeerInbox::default(), batch.clone())],
    }
    .render(/*manager*/ None)
    .finish()
}

fn answered(stop: AnswerStop) -> PeerTurnEnd {
    PeerTurnEnd::Answered {
        answer: "all green".into(),
        stop,
        report: None,
    }
}

// Covers: one boundary that takes notices of two sessions renders them
// once, in the order they arrived: one model input naming both sessions,
// and one transcript card per notice. A miss drops a session's news or
// shows it twice.
// Owner: started-session notices at the boundary.
#[test]
fn a_boundary_renders_one_card_per_notice_in_order() {
    let inbox = PeerInbox::default();
    inbox.expect_for_tests("child-a").tell_ended(
        Some("Fix the build".into()),
        answered(AnswerStop::EndTurn),
        Receipt::new(|| {}),
    );
    let child_b = inbox.expect_for_tests("child-b");
    child_b.tell_waiting(
        /*title*/ None,
        InputRequestId(3),
        "Pick a database".into(),
    );
    let batch = inbox.take();
    let cards: Vec<NotificationCard> = batch.rows().into_iter().map(|row| row.card).collect();

    let (model, transcript) = rendered(&batch).expect("the notices render");
    let named = |session: &str| model.find(session).expect("the session is named");
    let senders: Vec<String> = cards.iter().map(|card| card.sender.clone()).collect();
    let shown: Vec<NotificationCard> = transcript
        .0
        .into_iter()
        .map(|row| match row {
            DisplayRow::Notification(row) => row.card,
            other => panic!("a notice renders as a card, not {other:?}"),
        })
        .collect();

    assert_eq!(
        (named("child-a") < named("child-b"), senders, shown),
        (
            true,
            vec!["child-a".to_owned(), "child-b".to_owned()],
            cards
        )
    );
}

/// Each excerpt `prompt` quotes: the session it is labelled with, and its
/// one-line text.
fn quoted(prompt: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = prompt.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| {
            let session = line.strip_prefix("session ")?.strip_suffix(':')?;
            Some((session.to_owned(), (*lines.get(at + 2)?).to_owned()))
        })
        .collect()
}

// Covers: a question passed up quotes the note of the session that passed
// it, labelled with that session rather than the one asking, while its
// line still names the one asking; a question its asker told, or one
// passed up with nothing said, quotes nothing. A miss shows the lead the
// orchestrator's reading of the question as the worker's own words, or
// drops it.
// Owner: started-session notices.
#[test]
fn a_question_passed_up_quotes_the_note_of_the_session_that_passed_it() {
    let note = "the brand is the user's call";
    let cases = [
        (None, Vec::new()),
        (Some(""), Vec::new()),
        (
            Some(note),
            vec![("orchestrator".to_owned(), note.to_owned())],
        ),
    ];
    for (passed_note, expected) in cases {
        let inbox = PeerInbox::default();
        let (request, ask) = (InputRequestId(0), "Which color?".to_owned());
        match passed_note {
            None => inbox
                .expect_for_tests("worker")
                .tell_waiting(/*title*/ None, request, ask),
            Some(note) => inbox.tell_held(
                here("worker"),
                /*name*/ None,
                request,
                ask,
                Some(PassedUp {
                    by: here("orchestrator"),
                    note: Some(note.into()),
                }),
            ),
        }
        let prompt = inbox.take().prompt();
        let asking = prompt
            .lines()
            .filter(|line| line.starts_with("session worker: waiting_for_input"))
            .count();

        assert_eq!((asking, quoted(&prompt)), (1, expected), "{passed_note:?}");
    }
}

// Covers: an answer the model cut off or refused does not read as a success,
// and a question needs the reader while a finished answer is only notable. A
// report reads as its kind: only done as a success, and one left blank, or a
// session that stopped without a report, as a warning. Only a batch with a
// report that waits for an answer says how to give it. A miss tells the
// starter that a refused or blocked turn did its work, files a question
// among routine cards, or leaves the reporting session waiting on an answer
// written where it never hears it.
// Owner: started-session notices.
#[test]
fn a_notice_reads_as_what_its_session_did() {
    use NotificationOutcome as Outcome;
    use NotificationUrgency as Urgency;
    let ask = || PeerEvent::WaitingForInput {
        request: InputRequestId(3),
        ask: "Pick a database".into(),
        passed_up: None,
    };
    let ended = |stop| PeerEvent::TurnEnded(answered(stop));
    let reported = |stop, kind| {
        PeerEvent::TurnEnded(PeerTurnEnd::Answered {
            answer: "merged both".into(),
            stop,
            report: Some(kind),
        })
    };
    let cases = [
        (
            ended(AnswerStop::EndTurn),
            NotificationTone::Success,
            Outcome::Completed,
            Urgency::Notable,
        ),
        (
            ended(AnswerStop::MaxTokens),
            NotificationTone::Warning,
            Outcome::CutOff,
            Urgency::Notable,
        ),
        (
            ended(AnswerStop::Refusal),
            NotificationTone::Warning,
            Outcome::Refused,
            Urgency::Notable,
        ),
        (
            ask(),
            NotificationTone::Warning,
            Outcome::Question,
            Urgency::NeedsYou,
        ),
        (
            reported(AnswerStop::EndTurn, ReportKind::Done),
            NotificationTone::Success,
            Outcome::Reported,
            Urgency::Notable,
        ),
        (
            reported(AnswerStop::EndTurn, ReportKind::NeedsDecision),
            NotificationTone::Warning,
            Outcome::Reported,
            Urgency::Notable,
        ),
        (
            reported(AnswerStop::EndTurn, ReportKind::Blocked),
            NotificationTone::Error,
            Outcome::Reported,
            Urgency::Notable,
        ),
        (
            PeerEvent::TurnEnded(PeerTurnEnd::Answered {
                answer: " ".into(),
                stop: AnswerStop::EndTurn,
                report: Some(ReportKind::Done),
            }),
            NotificationTone::Warning,
            Outcome::Unreported,
            Urgency::Notable,
        ),
        (
            reported(AnswerStop::MaxTokens, ReportKind::Done),
            NotificationTone::Warning,
            Outcome::CutOff,
            Urgency::Notable,
        ),
        (
            reported(AnswerStop::Refusal, ReportKind::Done),
            NotificationTone::Warning,
            Outcome::Refused,
            Urgency::Notable,
        ),
        (
            PeerEvent::Unreported {
                answer: "waiting on CI".into(),
            },
            NotificationTone::Warning,
            Outcome::Unreported,
            Urgency::Notable,
        ),
        (
            PeerEvent::StoppedAsking {
                ask: "Pick a database".into(),
            },
            NotificationTone::Warning,
            Outcome::Unreported,
            Urgency::Notable,
        ),
        (
            PeerEvent::Restarted {
                pull_requests: vec!["https://github.com/acme/widgets/pull/12".into()],
            },
            NotificationTone::Warning,
            Outcome::Interrupted,
            Urgency::Notable,
        ),
    ];
    for (event, tone, outcome, urgency) in cases {
        let name = format!("{event:?}");
        let notice = PeerNotice {
            session: here("child"),
            from: None,
            name: None,
            event,
        };
        let row = notice.row();
        let info = row.info.expect("a notice is typed");
        let session = NotificationSubject::Session {
            id: SessionId::new("child"),
        };
        assert_eq!(
            (row.card.tone, info.urgency, &info.subject, &info.items[..]),
            (
                tone,
                urgency,
                &session,
                &[NotificationItem::new(
                    outcome,
                    urgency,
                    tone,
                    session.clone(),
                    row.card.title.clone()
                )][..]
            ),
            "{name}"
        );
    }

    let plain = PeerBatch::default().footer();
    let reports: [(&[Option<ReportKind>], bool); 5] = [
        (&[None], false),
        (&[Some(ReportKind::Done)], false),
        (&[Some(ReportKind::NeedsDecision)], true),
        (&[Some(ReportKind::Blocked)], true),
        (&[Some(ReportKind::Blocked), Some(ReportKind::Done)], true),
    ];
    for (kinds, says_how_to_answer) in reports {
        let notices = kinds
            .iter()
            .map(|&report| PeerNotice {
                session: here("child"),
                from: None,
                name: None,
                event: PeerEvent::TurnEnded(PeerTurnEnd::Answered {
                    answer: "merged both".into(),
                    stop: AnswerStop::EndTurn,
                    report,
                }),
            })
            .collect();
        let batch = PeerBatch {
            notices,
            ..PeerBatch::default()
        };
        assert_eq!(
            !batch.prompt().ends_with(&plain),
            says_how_to_answer,
            "{kinds:?}"
        );
    }
}

/// What one step does to the inbox.
#[derive(Debug)]
enum Step {
    /// Session `0` asks question `1`.
    Ask(&'static str, u64),
    /// Session `0`'s turn ends.
    End(&'static str),
    /// A boundary takes the notices; the next [`Step::Restore`] puts them
    /// back.
    Take,
    Restore,
}

fn asking(session: &str, request: u64) -> PeerNotice {
    PeerNotice {
        session: here(session),
        from: None,
        name: None,
        event: PeerEvent::WaitingForInput {
            request: InputRequestId(request),
            ask: "input".into(),
            passed_up: None,
        },
    }
}

fn ended(session: &str) -> PeerNotice {
    PeerNotice {
        session: here(session),
        from: None,
        name: None,
        event: PeerEvent::TurnEnded(PeerTurnEnd::Cancelled),
    }
}

// Covers: the inbox keeps each started session's latest notice, oldest
// session first, so a session that asked and then ended tells only of its
// end; a boundary that puts back what it took never hides a newer notice
// of the same session. A miss tells the starter twice, or tells it stale
// news.
// Owner: started-session notices.
#[test]
fn the_inbox_keeps_each_sessions_latest_notice() {
    let cases: [(&str, Vec<Step>, Vec<PeerNotice>); 3] = [
        (
            "an end replaces the question",
            vec![Step::Ask("a", 0), Step::End("b"), Step::End("a")],
            vec![ended("b"), ended("a")],
        ),
        (
            "a question that came after the take",
            vec![
                Step::Ask("a", 0),
                Step::Take,
                Step::Ask("a", 1),
                Step::Restore,
            ],
            vec![asking("a", 1)],
        ),
        (
            "a take put back goes first",
            vec![
                Step::Ask("a", 0),
                Step::Take,
                Step::Ask("b", 1),
                Step::Restore,
            ],
            vec![asking("a", 0), asking("b", 1)],
        ),
    ];
    for (name, steps, expected) in cases {
        let inbox = PeerInbox::default();
        let mut a = Some(inbox.expect_for_tests("a"));
        let mut b = Some(inbox.expect_for_tests("b"));
        let mut taken = PeerBatch::default();
        for step in steps {
            match step {
                Step::Ask(session, request) => {
                    let owed = if session == "a" { &a } else { &b };
                    owed.as_ref().unwrap().tell_waiting(
                        /*title*/ None,
                        InputRequestId(request),
                        "input".into(),
                    );
                }
                Step::End(session) => {
                    let owed = if session == "a" { &mut a } else { &mut b };
                    owed.take().unwrap().tell_ended(
                        /*title*/ None,
                        PeerTurnEnd::Cancelled,
                        Receipt::new(|| {}),
                    );
                }
                Step::Take => taken = inbox.take(),
                Step::Restore => inbox.restore(&taken),
            }
        }
        assert_eq!(inbox.take().notices, expected, "{name}");
    }
}

// Covers: a turn owes a notice once its prompt's registration is claimed,
// until it ends or its expectation goes unsent, as when the started session
// goes first; a later turn's expectation outlives the earlier one's; a
// registration that goes unclaimed, as for a refused prompt, owes nothing
// and cannot be claimed after. A leak keeps the starter loaded and active
// forever.
// Owner: started-session notices.
#[test]
fn a_turn_owes_a_notice_until_it_ends_or_goes() {
    let inbox = PeerInbox::default();
    let expecting = || (inbox.expecting(), inbox.outstanding());

    let refused = inbox.register(here("a"));
    let key = refused.key();
    let while_registered = expecting();
    drop(refused);
    let claimed_after_refusal = inbox.claim(&here("a"), &key).is_some();
    let owed = inbox.expect_for_tests("a");
    let while_owed = expecting();
    owed.tell_ended(
        /*title*/ None,
        PeerTurnEnd::Interrupted,
        Receipt::new(|| {}),
    );
    let once_told = expecting();
    inbox.take();
    let once_taken = expecting();
    let earlier = inbox.expect_for_tests("a");
    let later = inbox.expect_for_tests("a");
    drop(earlier);
    let with_a_later_turn = expecting();
    drop(later);
    let once_gone = expecting();

    assert_eq!(
        (
            while_registered,
            claimed_after_refusal,
            [
                while_owed,
                once_told,
                once_taken,
                with_a_later_turn,
                once_gone
            ]
        ),
        (
            (false, false),
            false,
            [
                (true, true),
                (false, true),
                (false, false),
                (true, true),
                (false, false),
            ]
        )
    );
}

// Covers: a notice's receipt runs only once a turn's boundary delivered
// the batch that holds it, as `boundary_sources::Reserved::commit` does,
// and stays with notices a turn put back; a notice a newer one of its
// session replaced runs its receipt with the newer one. A miss forgets an
// end or stop the daemon must tell again after a restart, or tells one
// twice.
// Owner: peer inbox delivery receipts.
#[test]
fn a_receipt_runs_once_its_notice_is_delivered() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    #[derive(Clone, Copy, Debug)]
    enum Delivery {
        Take,
        Restore,
        Commit,
    }
    use Delivery::{Commit, Restore, Take};
    // How many notices of the session are told, the steps, and how many
    // receipts ran.
    let cases = [
        (1, vec![Take], 0),
        (1, vec![Take, Commit], 1),
        (1, vec![Take, Restore], 0),
        (1, vec![Take, Restore, Take, Commit], 1),
        (2, vec![Take, Commit], 2),
    ];
    for (told, steps, expected) in cases {
        let name = format!("{told} told, {steps:?}");
        let ran = Arc::new(AtomicUsize::new(0));
        let inbox = PeerInbox::default();
        for _ in 0..told {
            let ran = Arc::clone(&ran);
            let receipt = Receipt::new(move || {
                ran.fetch_add(1, Ordering::Relaxed);
            });
            inbox.tell_ended(
                here("a"),
                /*name*/ None,
                PeerTurnEnd::Cancelled,
                receipt,
            );
        }
        let mut batch = PeerBatch::default();
        for step in steps {
            match step {
                Take => batch = inbox.take(),
                Restore => inbox.restore(&batch),
                Commit => inbox.commit(&mut batch),
            }
        }

        assert_eq!(ran.load(Ordering::Relaxed), expected, "{name}");
    }
}

// Covers: a turn hears from a session once a boundary of it offered that
// session's notice to a run that acts on it before its commit, or delivered
// it, and still after a batch so offered is put back, as its run ended; not
// when the notice was only taken, or put back unoffered; and the next turn
// hears from nobody until it takes one. A miss counts a prompt as a reply
// to a session the turn never heard from, refusing it for the peer
// conversation budget, or lets a reply go uncounted (#2410).
// Owner: peer inbox, whom a turn heard from.
#[test]
fn a_turn_hears_from_the_sessions_whose_notices_it_was_offered_or_delivered() {
    #[derive(Clone, Copy, Debug)]
    enum Delivery {
        Take,
        Offer,
        Restore,
        Commit,
        TurnBegan,
    }
    use Delivery::{Commit, Offer, Restore, Take, TurnBegan};
    let cases = [
        (vec![Take], false),
        (vec![Take, Restore], false),
        (vec![Take, Offer], true),
        (vec![Take, Offer, Restore], true),
        (vec![Take, Offer, Commit, TurnBegan], false),
        (vec![Take, Commit], true),
        (vec![Take, Restore, Take, Commit], true),
        (vec![Take, Commit, TurnBegan], false),
    ];
    for (steps, expected) in cases {
        let name = format!("{steps:?}");
        let inbox = PeerInbox::default();
        let receipt = Receipt::new(|| {});
        inbox.tell_ended(
            here("a"),
            /*name*/ None,
            PeerTurnEnd::Cancelled,
            receipt,
        );
        let mut batch = PeerBatch::default();
        for step in steps {
            match step {
                Take => batch = inbox.take(),
                Offer => inbox.offered(&batch),
                Restore => inbox.restore(&batch),
                Commit => inbox.commit(&mut batch),
                TurnBegan => inbox.turn_began(),
            }
        }

        assert_eq!(
            (inbox.heard_from(&here("a")), inbox.heard_from(&here("b"))),
            (expected, false),
            "{name}"
        );
    }
}

// Covers: every report of a session waits beside the others and its later
// news, in order, when a turn that took some puts them back too, and one
// told again, as by a starter's load that races the turn's end, waits once.
// Each is quoted under its kind. A miss drops a report that a newer notice
// of its session arrived after, tells one twice, or passes a later text off
// as the report.
// Owner: started-session notices.
#[test]
fn a_report_waits_beside_its_sessions_later_news() {
    #[derive(Clone, Copy, Debug)]
    enum Told {
        /// Tells the report that says this.
        Report(&'static str),
        /// Tells a plain end of a later turn, which answered this.
        End(&'static str),
        Take,
        Restore,
    }
    use Told::{End, Report as Reports, Restore, Take};
    let cases: [(&[Told], &[&str]); 5] = [
        (&[Reports("one"), Reports("two")], &["one", "two"]),
        (&[Reports("one"), Reports("one")], &["one"]),
        (&[End("ended"), Reports("one")], &["one"]),
        (
            &[Reports("one"), Take, Reports("two"), Restore],
            &["one", "two"],
        ),
        (
            &[Reports("one"), Take, Reports("one"), End("ended"), Restore],
            &["one", "ended"],
        ),
    ];
    for (steps, expected) in cases {
        let inbox = PeerInbox::default();
        let made = ["one", "two"].map(|text| {
            Report::new(
                ReportKind::NeedsDecision,
                text.to_owned(),
                AnswerStop::EndTurn,
            )
        });
        let mut taken = PeerBatch::default();
        for step in steps {
            let receipt = Receipt::new(|| {});
            match step {
                Reports(text) => {
                    let report = made.iter().find(|report| report.text == *text).unwrap();
                    inbox.tell_report(here("a"), /*name*/ None, report.clone(), receipt);
                }
                End(answer) => {
                    let end = PeerTurnEnd::Answered {
                        answer: (*answer).to_owned(),
                        stop: AnswerStop::EndTurn,
                        report: None,
                    };
                    inbox.tell_ended(here("a"), /*name*/ None, end, receipt);
                }
                Take => taken = inbox.take(),
                Restore => inbox.restore(&taken),
            }
        }

        let label = |text: &str| match text {
            "ended" => "a".to_owned(),
            _ => "a, reporting needs_decision".to_owned(),
        };
        let expected: Vec<_> = expected
            .iter()
            .map(|text| (label(text), (*text).to_owned()))
            .collect();
        assert_eq!(quoted(&inbox.take().prompt()), expected, "{steps:?}");
    }
}
