use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{Delivered, OwedAs, OwedWord, StarterNotice, Word, WordChange};
use crate::{
    app::{
        daemon_host::jobs::{
            JobId, JobRecord, JobRegistry, JobStore, TurnEnd, TurnRecord, WorkLeft,
        },
        mesh::addressed::Addressed,
    },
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

// Covers: the word a session that reports to its starter owes it, as its job
// keeps it across daemons. A prompt owes it, a report delivers it, an answer
// without one leaves it owed with that answer, and any other end is told as
// it is, that notice, kept with its turn, being its word; settling stops an
// unreported word, never while a turn runs, and a starter that loads stops a
// word nothing works on, never while a turn runs either, with no answer when
// a daemon's end stopped it; each stop is kept until its notice reaches that
// starter. A miss tells the lead a false "stopped without a report" as a
// prompt starts, tells it of a session that failed once more as it stops,
// loses the safety net across a restart, or tells a delivered stop again.
// Owner: daemon job registry, the word a reporting session owes.
#[test]
fn a_reporting_sessions_word_is_kept_until_its_notice_is_delivered() {
    use Step::{Owe, Restart, Settle, Start, StarterLoads, StopDelivered};
    let done = || Step::End(TurnEnd::Completed, WordChange::Reported);
    let silent = || Step::End(TurnEnd::Completed, answered("pushed"));
    let failed = || Step::End(TurnEnd::Failed("down".into()), WordChange::Told);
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
            "a starter loading refuses to stop a turn under way",
            vec![Owe, Start, StarterLoads],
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
            "a failed turn's end, told, is its word",
            vec![Owe, Start, failed()],
            vec![],
            None,
        ),
        (
            "a turn after a failed one owes nothing until a prompt",
            vec![Owe, Start, failed(), Start],
            vec![],
            None,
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
    ];

    for (name, steps, expected_stops, expected_word) in cases {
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
                }
                Step::End(end, word) => {
                    let notice = StarterNotice::Owed;
                    registry
                        .end_turn(&id, end, None, notice, word, WorkLeft::Nothing)
                        .unwrap();
                }
                Settle => stops.push(
                    registry
                        .stop_unreported(&id)
                        .map(|(_, answer)| Some(answer)),
                ),
                StarterLoads => {
                    let stop =
                        registry
                            .stop_word(&id, &starter)
                            .map(|stopped| match stopped.stop {
                                crate::app::peer_sessions::Stop::Unreported { answer } => {
                                    Some(answer)
                                }
                                crate::app::peer_sessions::Stop::Interrupted => None,
                                crate::app::peer_sessions::Stop::Asking { ask } => {
                                    panic!("{name}: asks {ask:?}, which no step does")
                                }
                                crate::app::peer_sessions::Stop::Held => {
                                    panic!("{name}: holds a message, which no step queues")
                                }
                            });
                    stops.push(stop);
                }
                StopDelivered(to) => {
                    let starter = match to {
                        Starter::Its => starter.clone(),
                        Starter::Another => Addressed::Here(rho_sdk::SessionId::new()),
                    };
                    registry.delivered(&id, &Delivered::Stopped { starter });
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

// Covers: a turn of a session that reports to its starter, which another
// session prompted, owes that prompter the notice of its end beside its
// starter's: a turn that tells its starter no end still owes the prompter,
// each is kept across daemons until its own notice is delivered, and a
// delivery to one leaves the other owed. A miss loses the prompter's notice
// across a restart, or tells one of them twice.
// Owner: daemon job registry, what a turn owes its prompter.
#[test]
fn a_prompters_notice_is_kept_beside_the_starters_until_each_is_delivered() {
    #[derive(Clone, Copy, Debug)]
    enum To {
        Starter,
        Prompter,
    }
    // What the turn's end owes its starter, which notices are delivered,
    // and then whether the starter and the prompter still have to be told.
    let cases = [
        ("an end", StarterNotice::Owed, vec![], (true, true)),
        (
            "an answer, which tells its reports alone",
            StarterNotice::Nothing,
            vec![],
            (false, true),
        ),
        (
            "the prompter's delivered",
            StarterNotice::Owed,
            vec![To::Prompter],
            (true, false),
        ),
        (
            "the starter's delivered",
            StarterNotice::Owed,
            vec![To::Starter],
            (false, true),
        ),
        (
            "both delivered",
            StarterNotice::Owed,
            vec![To::Starter, To::Prompter],
            (false, false),
        ),
    ];

    for (name, notice, delivered, expected) in cases {
        let home = TempDir::new().unwrap();
        let open = || JobRegistry::open(JobStore::open(home.path()).unwrap());
        let (starter, prompter) = (
            Addressed::Here(rho_sdk::SessionId::new()),
            Addressed::Here(rho_sdk::SessionId::new()),
        );
        let job = JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work"),
            rho_sdk::SessionId::new(),
        );
        let id = job.id.clone();
        let registry = open();
        registry.register(job).unwrap();
        let record = TurnRecord::starting(/*key*/ None);
        let turn = record.id.clone();
        registry
            .start_turn(&id, record, CallerContext::ROOT)
            .unwrap();
        registry.owe_starter(&id, &turn, &starter);
        registry.owe_prompter(&id, &turn, &prompter);
        registry
            .end_turn(
                &id,
                TurnEnd::Completed,
                None,
                notice,
                WordChange::Keep,
                WorkLeft::Nothing,
            )
            .unwrap();
        for to in delivered {
            let starter = match to {
                To::Starter => starter.clone(),
                To::Prompter => prompter.clone(),
            };
            let turn = turn.clone();
            registry.delivered(&id, &Delivered::End { turn, starter });
        }
        drop(registry);
        let registry = open();
        let owed = |session: &Addressed| registry.untold_end(&id, session).is_some();

        assert_eq!((owed(&starter), owed(&prompter)), expected, "{name}");
    }
}

// Covers: a turn that ended before it began still owes its end to a starter
// that heard nothing of it: one its session reports to, or one that started the
// interrupted turn it continues. A miss loses that starter's only notice.
// Owner: daemon job registry.
#[test]
fn a_turn_that_never_began_forgets_only_who_its_prompt_answered() {
    let home = TempDir::new().unwrap();
    let jobs = JobRegistry::open(JobStore::open(home.path()).unwrap());
    let starter = Addressed::Here(rho_sdk::SessionId::new());
    let mut owed = Vec::new();
    for (reports, continues) in [(false, false), (true, false), (false, true)] {
        let session = rho_sdk::SessionId::new();
        let mut job = JobRecord::new_session(JobId::generate(), PathBuf::from("/work"), session);
        let turn = TurnRecord::starting(None);
        let (id, turn_id) = (job.id.clone(), turn.id.clone());
        job.turn = Some(turn);
        jobs.register(job).unwrap();
        jobs.set_reports_to(&id, reports.then_some(&starter));
        jobs.owe_starter(&id, &turn_id, &starter);
        if continues {
            jobs.turn_began(&id, &turn_id, /*message*/ None);
        }

        jobs.forget_prompter(&id, &turn_id);

        owed.push(jobs.owed_of(&id));
    }
    let kept = vec![(OwedAs::Starter, starter)];
    assert_eq!(owed, [Vec::new(), kept.clone(), kept]);
}
