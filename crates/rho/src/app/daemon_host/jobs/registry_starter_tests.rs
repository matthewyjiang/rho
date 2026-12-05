use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{Delivered, OwedWord, StarterNotice, Word, WordChange};
use crate::{
    app::daemon_host::jobs::{JobId, JobRecord, JobRegistry, JobStore, TurnEnd, TurnRecord},
    caller_context::CallerContext,
};

/// One thing that happens to a reporting session's job.
#[derive(Clone, Debug)]
enum Step {
    /// Its starter prompts it.
    Owe,
    Start,
    End(TurnEnd, WordChange),
    /// It settles with nothing left to wake it.
    Settle,
    /// Its starter loads and finds it not at work.
    StarterLoads,
    /// The stop notice reaches this starter, or another one.
    StopDelivered(Starter),
    /// The end notice of the last turn reaches its starter.
    EndDelivered,
    /// The daemon ends, and the next one starts over its records.
    Restart,
}

#[derive(Clone, Copy, Debug)]
enum Starter {
    Its,
    Another,
}

/// What a stop told: the answer it quotes, absent for a stop with none,
/// or `None` for a stop refused.
type Stop = Option<Option<String>>;

fn answered(answer: &str) -> WordChange {
    WordChange::Answered {
        answer: answer.into(),
    }
}

fn unreported(answer: &str) -> Option<Word> {
    Some(Word::Unreported {
        answer: answer.into(),
    })
}

fn stopped(answer: Option<&str>) -> Option<Word> {
    Some(Word::Stopped {
        answer: answer.map(str::to_owned),
    })
}

// Covers: the word a session that reports to its starter owes it, as its
// job keeps it across daemons. A prompt owes it, a report delivers it, an
// answer without one leaves it owed with that answer, and any other end
// stops it; settling stops an unreported word, never while a turn runs,
// and a starter that loads stops a word nothing works on, with no answer
// when a daemon's end stopped it; each stop is kept until its notice, or
// the notice of the end it rode with, reaches that starter. A miss tells
// the lead a false "stopped without a report" as a prompt starts, loses
// the safety net across a restart, or tells a delivered stop again.
// Owner: daemon job registry, the word a reporting session owes.
#[test]
fn a_reporting_sessions_word_is_kept_until_its_notice_is_delivered() {
    use Step::{EndDelivered, Owe, Restart, Settle, Start, StarterLoads, StopDelivered};
    let done = || Step::End(TurnEnd::Completed, WordChange::Reported);
    let silent = || Step::End(TurnEnd::Completed, answered("pushed"));
    // The steps, what each stop told (the answer, or none for a refused
    // stop), and the word once the next daemon reads the record.
    let cases = vec![
        (
            "a prompt owes a report",
            vec![Owe, Start],
            vec![],
            Some(Word::Working),
        ),
        (
            "a report delivers it",
            vec![Owe, Start, done()],
            vec![],
            None,
        ),
        (
            "an answer without one leaves it owed with that answer",
            vec![Owe, Start, silent()],
            vec![],
            unreported("pushed"),
        ),
        (
            "settling stops an unreported word",
            vec![Owe, Start, silent(), Settle],
            vec![Some(Some("pushed".into()))],
            stopped(Some("pushed")),
        ),
        (
            "a turn under way refuses the stop",
            vec![Owe, Start, silent(), Start, Settle],
            vec![None],
            Some(Word::Working),
        ),
        (
            "a turn starting puts a stopped word back to work",
            vec![Owe, Start, silent(), Settle, Start],
            vec![Some(Some("pushed".into()))],
            Some(Word::Working),
        ),
        (
            "a failed turn stops it",
            vec![
                Owe,
                Start,
                Step::End(TurnEnd::Failed("down".into()), WordChange::Stopped),
            ],
            vec![],
            stopped(None),
        ),
        (
            "a restart leaves it working until the starter loads",
            vec![Owe, Start, Restart],
            vec![],
            Some(Word::Working),
        ),
        (
            "a starter loading after a restart stops it with no answer",
            vec![Owe, Start, Restart, StarterLoads],
            vec![Some(None)],
            stopped(None),
        ),
        (
            "a stop is kept until delivered",
            vec![Owe, Start, silent(), Settle, Restart, StarterLoads],
            vec![Some(Some("pushed".into())), Some(Some("pushed".into()))],
            stopped(Some("pushed")),
        ),
        (
            "a delivered stop is gone",
            vec![Owe, Start, silent(), Settle, StopDelivered(Starter::Its)],
            vec![Some(Some("pushed".into()))],
            None,
        ),
        (
            "another starter's delivery changes nothing",
            vec![
                Owe,
                Start,
                silent(),
                Settle,
                StopDelivered(Starter::Another),
            ],
            vec![Some(Some("pushed".into()))],
            stopped(Some("pushed")),
        ),
        (
            "an end delivered takes the stop told with it",
            vec![Owe, Start, Restart, StarterLoads, EndDelivered],
            vec![Some(None)],
            None,
        ),
    ];

    for (name, steps, expected_stops, expected_word) in cases {
        let home = TempDir::new().unwrap();
        let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
        let starter = rho_sdk::SessionId::new();
        let job = JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        );
        let id = job.id.clone();
        let mut registry = open();
        registry.register(job).unwrap();
        let mut turn = None;
        let mut stops: Vec<Stop> = Vec::new();
        for step in steps {
            match step {
                Owe => registry.owe_word(&id, &starter),
                Start => {
                    let record = TurnRecord::starting(/*key*/ None);
                    let started = record.id.clone();
                    registry
                        .start_turn(&id, record, CallerContext::ROOT)
                        .unwrap();
                    registry.owe_starter(&id, &started, &starter);
                    turn = Some(started);
                }
                Step::End(end, word) => {
                    let notice = StarterNotice::Owed { report: None };
                    registry.end_turn(&id, end, None, notice, word).unwrap();
                }
                Settle => stops.push(
                    registry
                        .stop_unreported(&id)
                        .map(|(_, answer)| Some(answer)),
                ),
                StarterLoads => {
                    stops.push(registry.stop_word(&id, &starter).map(|stop| stop.answer));
                }
                StopDelivered(to) => {
                    let starter = match to {
                        Starter::Its => starter.clone(),
                        Starter::Another => rho_sdk::SessionId::new(),
                    };
                    registry.delivered(&id, &Delivered::Stopped { starter });
                }
                EndDelivered => {
                    let turn = turn.clone().expect("a turn started");
                    let starter = starter.clone();
                    registry.delivered(&id, &Delivered::End { turn, starter });
                }
                Restart => {
                    drop(registry);
                    registry = open();
                }
            }
        }
        drop(registry);
        let word = open().word_of(&id).map(|owed: OwedWord| {
            assert_eq!(owed.starter, starter, "{name}");
            owed.word
        });

        assert_eq!((stops, word), (expected_stops, expected_word), "{name}");
    }
}
