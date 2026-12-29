use std::{
    collections::BTreeMap,
    time::{Duration, UNIX_EPOCH},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ErrorCode, InputAnswer, InputRequestId, QuestionAnswer, Resolution, SecretValue,
    SessionSecretAsk,
};
use rho_sdk::{ApprovalDecision, HostInputRefusal, HostInputResponse, HostInputSource};
use tokio::sync::mpsc;

use super::{AgentAnswerer, Asker, Inputs};
use crate::{
    app::{
        daemon_host::jobs::PersonWaits,
        daemon_host::sessions::test_events::{
            approval, approval_withdrawn, elicitation, plan, question, question_id,
            question_with_fallback, question_withdrawn, secret, secret_target,
        },
        session_runtime::{ApprovalId, PlanApprovalId, SecretAskId, SessionEvent, TurnControl},
    },
    permission_policy::Away,
    tools::{plan_exit::PlanExitDecision, request_secret::SecretOutcome},
};
use rho_other_agents::permission::PermissionMode;

/// The id a new session's first request gets.
const FIRST: InputRequestId = InputRequestId(0);

/// Opens the request `event` asks in `inputs`, returning its id and the
/// channel its answer reaches.
fn open(
    inputs: &mut Inputs,
    event: &SessionEvent,
) -> (InputRequestId, mpsc::UnboundedReceiver<TurnControl>) {
    let (control, answers) = mpsc::unbounded_channel();
    inputs.note(Asker::Turn, &control, event, UNIX_EPOCH);
    (opened(inputs).id, answers)
}

/// The request the last change opened, its only one.
fn opened(inputs: &mut Inputs) -> wire::InputRequest {
    match inputs.take_events().as_slice() {
        [wire::SessionEvent::InputRequested { request }] => (**request).clone(),
        _ => panic!("the event opens a request"),
    }
}

/// Whether a request took an answer, or the code that refused it.
fn code<T>(result: Result<T, rho_protocol::RpcError>) -> Result<(), Option<ErrorCode>> {
    result.map(drop).map_err(|error| error.error_code())
}

fn resolved(id: InputRequestId, resolution: Resolution) -> wire::SessionEvent {
    wire::SessionEvent::InputResolved { id, resolution }
}

fn answers(pairs: &[(&str, &[&str])]) -> InputAnswer {
    InputAnswer::Answers {
        answers: pairs
            .iter()
            .map(|(question, values)| {
                (
                    (*question).to_owned(),
                    values.iter().map(|value| (*value).to_owned()).collect(),
                )
            })
            .collect::<BTreeMap<_, _>>(),
    }
}

/// What the turn got for an answer, or the error code the client did.
#[derive(Debug, PartialEq)]
enum Outcome {
    Turn(TurnControl),
    Refused(ErrorCode),
}

// Covers: each kind of request hands the turn the answer a client gave in
// the runtime's terms (a deny without a reason says the user denied it, a
// plan approval only into a mode it offers, answers only when they fit the
// questions), and refuses an answer meant for another kind, leaving the
// request open.
// Owner: daemon input requests.
#[test]
fn a_request_hands_the_turn_only_the_answers_it_takes() {
    let question_answered = HostInputResponse::new().answer("answer", ["yes"]);
    let cases = [
        (
            approval(0),
            InputAnswer::AllowOnce,
            Outcome::Turn(TurnControl::RespondApproval {
                id: ApprovalId::nth(0),
                decision: ApprovalDecision::AllowOnce,
            }),
        ),
        (
            approval(0),
            InputAnswer::Deny { reason: None },
            Outcome::Turn(TurnControl::RespondApproval {
                id: ApprovalId::nth(0),
                decision: ApprovalDecision::Deny {
                    reason: "denied by user".into(),
                },
            }),
        ),
        (
            approval(0),
            InputAnswer::KeepPlanning { feedback: None },
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            plan(0),
            InputAnswer::ApprovePlan {
                mode: wire::PermissionMode::Auto,
                feedback: None,
            },
            Outcome::Turn(TurnControl::AnswerPlan {
                id: PlanApprovalId::nth(0),
                answer: PlanExitDecision::approve(PermissionMode::Auto),
            }),
        ),
        (
            plan(0),
            InputAnswer::KeepPlanning {
                feedback: Some("smaller steps".into()),
            },
            Outcome::Turn(TurnControl::AnswerPlan {
                id: PlanApprovalId::nth(0),
                answer: PlanExitDecision::keep_planning()
                    .with_feedback(Some("smaller steps".into())),
            }),
        ),
        (
            plan(0),
            InputAnswer::ApprovePlan {
                mode: wire::PermissionMode::Bypass,
                feedback: None,
            },
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            plan(0),
            InputAnswer::AllowOnce,
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            question("q"),
            answers(&[("answer", &["yes"])]),
            Outcome::Turn(TurnControl::AnswerQuestion {
                id: question_id("q"),
                answer: Ok(question_answered),
            }),
        ),
        (
            question("q"),
            InputAnswer::Decline,
            Outcome::Turn(TurnControl::AnswerQuestion {
                id: question_id("q"),
                answer: Err(HostInputRefusal::Declined),
            }),
        ),
        (
            question("q"),
            answers(&[("answer", &["no"])]),
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            question("q"),
            answers(&[("other", &["yes"])]),
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            question("q"),
            InputAnswer::AllowOnce,
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            question("q"),
            InputAnswer::Secret {
                value: SecretValue::new("tok"),
            },
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            secret(0),
            InputAnswer::Decline,
            Outcome::Turn(TurnControl::AnswerSecret {
                id: SecretAskId::nth_for_tests(0),
                outcome: SecretOutcome::Declined,
            }),
        ),
        // A value is stored through `take_secret`, never handed over here.
        (
            secret(0),
            InputAnswer::Secret {
                value: SecretValue::new("tok"),
            },
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
        (
            secret(0),
            InputAnswer::AllowOnce,
            Outcome::Refused(ErrorCode::InvalidParams),
        ),
    ];
    for (index, (event, answer, expected)) in cases.into_iter().enumerate() {
        let mut inputs = Inputs::new(/*question_timeout*/ None, FIRST);
        let (id, mut turn) = open(&mut inputs, &event);
        let refused = matches!(expected, Outcome::Refused(_));

        let outcome = match inputs.answer(id, answer.clone(), /*fingerprint*/ None) {
            Ok(_) => {
                inputs.send_answers();
                Outcome::Turn(turn.try_recv().expect("the turn got the answer"))
            }
            Err(error) => Outcome::Refused(error.error_code().expect("a known code")),
        };

        assert_eq!(outcome, expected, "case {index}: answered {answer:?}");
        // A refused answer leaves the request open; an accepted one tells
        // clients it was answered.
        let told = if refused {
            Vec::new()
        } else {
            vec![resolved(id, Resolution::Answered)]
        };
        assert_eq!(
            (inputs.waiting(), inputs.take_events()),
            (refused, told),
            "case {index}"
        );
    }
}

/// A subagent's asker: run `run-1`, writing session `child-1`.
fn subagent() -> Asker {
    Asker::Subagent(wire::SubagentRef::new(
        "run-1",
        Some(wire::SessionId::new("child-1")),
    ))
}

/// One answer a session gives through `answer_question`, and what it gets.
struct SessionAnswerRow {
    case: &'static str,
    asker: Asker,
    event: SessionEvent,
    answer: QuestionAnswer,
    /// What the asker's turn gets, or the code that refuses the answer.
    expected: Result<TurnControl, ErrorCode>,
}

// Covers: the path an agent answers through, as the session that started
// the asker or as an agent outside any session, takes only a question anyone
// but the user may answer: an approval, a plan approval, and an MCP
// server's elicitation (user-only), the turn's own or one a subagent
// forwards, are refused, stay open for a person, and reach no turn; a
// question hands its turn the answers as that agent's, never the user's,
// and tells clients who answered it.
// Owner: daemon input requests.
#[test]
fn only_a_question_takes_an_agents_answer() {
    let answerers = [
        (
            AgentAnswerer::StartingSession,
            HostInputSource::Session,
            Resolution::AnsweredBySession,
        ),
        (
            AgentAnswerer::Outside,
            HostInputSource::Agent,
            Resolution::AnsweredByAgent,
        ),
    ];
    for (by, source, resolution) in answerers {
        answer_rows(by, source, resolution);
    }
}

/// Runs [`only_a_question_takes_an_agents_answer`]'s rows for `by`, whose
/// answer to a question carries `source` and closes it as `resolution`.
fn answer_rows(by: AgentAnswerer, source: HostInputSource, resolution: Resolution) {
    let yes = || QuestionAnswer::Answers {
        answers: [("answer".to_owned(), vec!["yes".to_owned()])].into(),
    };
    let rows = [
        // A person alone answers either kind of approval; both stay, since
        // each is its own request kind that a change could let through alone.
        SessionAnswerRow {
            case: "approval",
            asker: Asker::Turn,
            event: approval(0),
            answer: QuestionAnswer::Decline,
            expected: Err(ErrorCode::InvalidParams),
        },
        SessionAnswerRow {
            case: "plan approval",
            asker: Asker::Turn,
            event: plan(0),
            answer: yes(),
            expected: Err(ErrorCode::InvalidParams),
        },
        SessionAnswerRow {
            case: "secret ask",
            asker: Asker::Turn,
            event: secret(0),
            answer: QuestionAnswer::Decline,
            expected: Err(ErrorCode::InvalidParams),
        },
        SessionAnswerRow {
            case: "elicitation",
            asker: Asker::Turn,
            event: elicitation("q"),
            answer: yes(),
            expected: Err(ErrorCode::InvalidParams),
        },
        SessionAnswerRow {
            case: "a subagent's elicitation",
            asker: subagent(),
            event: elicitation("q"),
            answer: QuestionAnswer::Decline,
            expected: Err(ErrorCode::InvalidParams),
        },
        SessionAnswerRow {
            case: "question",
            asker: Asker::Turn,
            event: question("q"),
            answer: yes(),
            expected: Ok(TurnControl::AnswerQuestion {
                id: question_id("q"),
                answer: Ok(HostInputResponse::new()
                    .answer("answer", ["yes"])
                    .with_source(source)),
            }),
        },
    ];
    for row in rows {
        let mut inputs = Inputs::new(/*question_timeout*/ None, FIRST);
        let (control, mut turn) = mpsc::unbounded_channel();
        inputs.note(row.asker, &control, &row.event, UNIX_EPOCH);
        let id = opened(&mut inputs).id;

        let result = inputs
            .answer_question(id, row.answer, by)
            .map_err(|error| error.error_code());
        inputs.send_answers();

        let expected = match row.expected {
            Ok(delivered) => (
                Ok(()),
                Some(delivered),
                vec![resolved(id, resolution)],
                false,
            ),
            Err(code) => (Err(Some(code)), None, Vec::new(), true),
        };
        assert_eq!(
            (
                result,
                turn.try_recv().ok(),
                inputs.take_events(),
                inputs.open.contains_key(&id),
            ),
            expected,
            "{} by {by:?}",
            row.case
        );
    }
}

// Covers: a subagent's question is not the turn's: clients are told whose
// it is, down to the subagent's run and session, the turn's end leaves it
// open, and no turn waits on it, so the job does not wait for input. A
// person who answers it waits for the subagent's result, not for the next
// turn, which does not take the answer.
// Owner: daemon input requests.
#[test]
fn a_subagents_question_outlives_the_turn() {
    let mut inputs = Inputs::new(/*question_timeout*/ None, FIRST);
    let (turns, _turn) = open(&mut inputs, &approval(0));
    let (control, _answers) = mpsc::unbounded_channel();
    inputs.note(subagent(), &control, &question("q"), UNIX_EPOCH);
    let asked = opened(&mut inputs);
    let subagents = asked.id;

    inputs.withdraw_turn();

    assert_eq!(
        (
            asked.asker,
            asked.subagent,
            inputs.take_events(),
            inputs.waiting(),
            inputs
                .answer(subagents, InputAnswer::Decline, /*fingerprint*/ None)
                .unwrap()
                .answer_waits_for(),
        ),
        (
            wire::InputAsker::Subagent,
            Some(wire::SubagentRef::new(
                "run-1",
                Some(wire::SessionId::new("child-1"))
            )),
            vec![wire::SessionEvent::InputResolved {
                id: turns,
                resolution: Resolution::Withdrawn,
            }],
            false,
            PersonWaits::Result,
        )
    );
}

// Covers: the first answer takes the request, so a second client's answer,
// or one to a request the turn withdrew, is refused as not open and reaches
// no turn; the answer reaches its turn only once it is sent, after clients
// were told; a withdrawal closes only the request of the model turn that
// asked, and none an answer already closed; an answer to a model turn that
// ended without withdrawing its request is refused and tells clients the
// request was withdrawn; ids stay unique after requests close.
// Owner: daemon input requests.
#[test]
fn only_the_first_answer_to_an_open_request_wins() {
    let code = |error: rho_protocol::RpcError| error.error_code();
    let mut inputs = Inputs::new(/*question_timeout*/ None, FIRST);
    let (approved, mut turn) = open(&mut inputs, &approval(0));
    let (asked, _asking) = open(&mut inputs, &question("q"));
    let (abandoned, ended) = open(&mut inputs, &approval(1));
    drop(ended);
    // The model turn that asked `asked` withdraws it; another model turn's
    // withdrawal of a request with the same runtime id closes nothing.
    let (other_turn, _) = mpsc::unbounded_channel();
    let (asking_turn, _) = mpsc::unbounded_channel();
    inputs.note(Asker::Turn, &asking_turn, &question("q"), UNIX_EPOCH);
    let reasked = opened(&mut inputs);

    let first = inputs
        .answer(approved, InputAnswer::AllowOnce, /*fingerprint*/ None)
        .map(drop)
        .map_err(code);
    let second = inputs
        .answer(
            approved,
            InputAnswer::Deny { reason: None },
            /*fingerprint*/ None,
        )
        .map_err(code);
    inputs.note(Asker::Turn, &other_turn, &approval_withdrawn(0), UNIX_EPOCH);
    inputs.note(
        Asker::Turn,
        &other_turn,
        &question_withdrawn("q"),
        UNIX_EPOCH,
    );
    inputs.note(
        Asker::Turn,
        &asking_turn,
        &question_withdrawn("q"),
        UNIX_EPOCH,
    );
    let to_withdrawn = inputs
        .answer(reasked.id, InputAnswer::Decline, /*fingerprint*/ None)
        .map_err(code);
    let to_ended = inputs
        .answer(abandoned, InputAnswer::AllowOnce, /*fingerprint*/ None)
        .map_err(code);
    let before_sending = turn.try_recv().ok();
    inputs.send_answers();
    let delivered = [before_sending, turn.try_recv().ok(), turn.try_recv().ok()];

    assert_eq!(
        (
            first,
            second,
            to_withdrawn,
            to_ended,
            inputs.take_events(),
            delivered,
            inputs.waiting(),
            [approved, asked, abandoned, reasked.id],
        ),
        (
            Ok(()),
            Err(Some(ErrorCode::InputNotOpen)),
            Err(Some(ErrorCode::InputNotOpen)),
            Err(Some(ErrorCode::InputNotOpen)),
            vec![
                resolved(approved, Resolution::Answered),
                resolved(reasked.id, Resolution::Withdrawn),
                resolved(abandoned, Resolution::Withdrawn),
            ],
            [
                None,
                Some(TurnControl::RespondApproval {
                    id: ApprovalId::nth(0),
                    decision: ApprovalDecision::AllowOnce,
                }),
                None,
            ],
            // `asked`, whose model turn withdrew nothing, is still open.
            true,
            [
                InputRequestId(0),
                InputRequestId(1),
                InputRequestId(2),
                InputRequestId(3)
            ],
        )
    );
}

/// A session's question timeout in these tests; every request opens at
/// `UNIX_EPOCH`, so one that times out has its deadline this far past it.
const QUESTION_TIMEOUT: Duration = Duration::from_secs(60);

// Covers: an answer echoing the fingerprint a push carried for a request is
// taken only while the request open under that id asks what it names:
// another request's leaves it open (a secret ask too, before anything is
// stored), the push's own is then taken, a request that closed is not
// open, and an answer without one, as from a client that saw the request,
// is not checked.
// Owner: daemon input requests.
#[test]
fn an_answers_fingerprint_must_be_its_open_requests() {
    let pushed = |request: &wire::InputRequest| {
        crate::app::push::trigger::due_for(&wire::SessionId::new("s"), request)
            .fingerprint
            .expect("the ask has a fingerprint")
    };
    let mut inputs = Inputs::new(/*question_timeout*/ None, FIRST);
    let (control, _answers) = mpsc::unbounded_channel();
    let mut ask = |event: &SessionEvent| {
        inputs.note(Asker::Turn, &control, event, UNIX_EPOCH);
        opened(&mut inputs)
    };
    let (approved, planned, closed, secret_ask) = (
        ask(&approval(0)),
        ask(&plan(1)),
        ask(&approval(2)),
        ask(&secret(3)),
    );
    inputs
        .answer(closed.id, InputAnswer::AllowOnce, /*fingerprint*/ None)
        .unwrap();
    let other = pushed(&planned);

    let outcomes = [
        code(inputs.answer(approved.id, InputAnswer::AllowOnce, Some(&other))),
        code(inputs.begin_secret(secret_ask.id, Some(&other))),
        code(inputs.answer(
            approved.id,
            InputAnswer::AllowOnce,
            Some(&pushed(&approved)),
        )),
        code(inputs.answer(closed.id, InputAnswer::AllowOnce, Some(&pushed(&closed)))),
        code(inputs.answer(
            planned.id,
            InputAnswer::KeepPlanning { feedback: None },
            /*fingerprint*/ None,
        )),
        code(inputs.answer(
            secret_ask.id,
            InputAnswer::Decline,
            Some(&pushed(&secret_ask)),
        )),
    ];

    assert_eq!(
        outcomes,
        [
            Err(Some(ErrorCode::FingerprintMismatch)),
            Err(Some(ErrorCode::FingerprintMismatch)),
            Ok(()),
            Err(Some(ErrorCode::InputNotOpen)),
            Ok(()),
            Ok(()),
        ]
    );
}

// Covers: only a question whose agent offered fallback answers, in a
// session whose questions time out, gets a timeout: clients see when and
// with what the daemon answers it, and the agent's assumption only when it
// gave one, and the caller is handed the timeout to run.
// Owner: daemon input requests.
#[test]
fn only_a_question_with_fallback_answers_times_out() {
    let times_out = |reason: &str, assumption: Option<&str>| {
        (
            Some(wire::InputTimeout {
                deadline_ms: 60_000,
                queued: false,
                answer: answers(&[("answer", &["yes"])]),
                reason: reason.into(),
                assumption: assumption.map(str::to_owned),
            }),
            vec![(InputRequestId(0), QUESTION_TIMEOUT)],
        )
    };
    let cases = [
        (
            "question with fallback answers and an assumption",
            Some(QUESTION_TIMEOUT),
            question_with_fallback("q", Some("safe default")),
            times_out("safe default", Some("safe default")),
        ),
        (
            "question with fallback answers and no assumption",
            Some(QUESTION_TIMEOUT),
            question_with_fallback("q", None),
            times_out("yes", None),
        ),
        (
            "question without",
            Some(QUESTION_TIMEOUT),
            question("q"),
            (None, Vec::new()),
        ),
        (
            "approval",
            Some(QUESTION_TIMEOUT),
            approval(0),
            (None, Vec::new()),
        ),
        (
            "questions do not time out",
            None,
            question_with_fallback("q", Some("safe default")),
            (None, Vec::new()),
        ),
    ];
    for (case, question_timeout, event, expected) in cases {
        let mut inputs = Inputs::new(question_timeout, FIRST);
        let (control, _turn) = mpsc::unbounded_channel();
        inputs.note(Asker::Turn, &control, &event, UNIX_EPOCH);
        let request = opened(&mut inputs);

        assert_eq!(
            (request.timeout, inputs.take_timeouts()),
            expected,
            "{case}"
        );
    }
}

// Covers: a question that waits for a person who is away, or one declined for
// them though they are there or its fallback will answer it.
// Owner: daemon input requests.
#[test]
fn a_question_that_would_wait_for_someone_away_is_declined() {
    let cases = [
        ("away", true, question("q"), true),
        ("there", false, question("q"), false),
        ("fallback", true, question_with_fallback("q", None), false),
        ("approval", true, approval(0), false),
    ];
    for (case, away, event, declined) in cases {
        let mut inputs = Inputs::new(Some(QUESTION_TIMEOUT), FIRST);
        inputs.away = Away::when(move || away);
        let (control, mut turn) = mpsc::unbounded_channel();
        inputs.note(Asker::Turn, &control, &event, UNIX_EPOCH);
        inputs.send_answers();

        let answer = TurnControl::AnswerQuestion {
            id: question_id("q"),
            answer: Err(HostInputRefusal::Unattended),
        };
        assert_eq!(turn.try_recv().ok(), declined.then_some(answer), "{case}");
        assert_eq!(inputs.take_events().is_empty(), declined, "{case}");
        assert_eq!(inputs.waiting(), !declined, "{case}");
    }
}

/// Something that happens to an open question with a timeout.
#[derive(Clone, Copy, Debug)]
enum Step {
    Answer,
    Hold,
    EndTurn,
    TimeOut,
}

/// What came of a question with a timeout after some steps.
#[derive(Debug, PartialEq)]
struct Played {
    /// The codes of the steps refused.
    refused: Vec<ErrorCode>,
    events: Vec<wire::SessionEvent>,
    turn: Option<TurnControl>,
    open: bool,
}

/// Opens the question `event` asks in a session whose questions time out,
/// plays `steps` on it, and reports what came of it.
fn play(event: &SessionEvent, steps: &[Step]) -> Played {
    let mut inputs = Inputs::new(Some(QUESTION_TIMEOUT), FIRST);
    let (id, mut turn) = open(&mut inputs, event);
    let mut refused = Vec::new();
    for step in steps {
        let result = match step {
            Step::Answer => inputs
                .answer(id, InputAnswer::Decline, /*fingerprint*/ None)
                .map(drop),
            Step::Hold => inputs.hold(id),
            Step::EndTurn => {
                turn.close();
                Ok(())
            }
            Step::TimeOut => {
                inputs.time_out(id);
                Ok(())
            }
        };
        refused.extend(result.err().and_then(|error| error.error_code()));
    }
    inputs.send_answers();
    Played {
        refused,
        events: inputs.take_events(),
        turn: turn.try_recv().ok(),
        open: inputs.waiting(),
    }
}

// Covers: a question still open and not held when its timeout fires hands
// the turn its fallback answers, marked as the fallback, and tells clients
// it timed out; one answered or held first, or whose model turn ended,
// does not time out.
// Owner: daemon input requests.
#[test]
fn a_question_times_out_only_while_open_and_not_held() {
    let id = InputRequestId(0);
    let cases = [
        (
            "nobody answered",
            &[Step::TimeOut][..],
            vec![resolved(id, Resolution::TimedOut)],
            Some(TurnControl::AnswerQuestion {
                id: question_id("q"),
                answer: Ok(HostInputResponse::new()
                    .answer("answer", ["yes"])
                    .with_source(HostInputSource::TimeoutFallback)),
            }),
            false,
        ),
        (
            "answered first",
            &[Step::Answer, Step::TimeOut],
            vec![resolved(id, Resolution::Answered)],
            Some(TurnControl::AnswerQuestion {
                id: question_id("q"),
                answer: Err(HostInputRefusal::Declined),
            }),
            false,
        ),
        (
            "held first",
            &[Step::Hold, Step::TimeOut],
            vec![wire::SessionEvent::InputHeld { id }],
            None,
            true,
        ),
        (
            "model turn ended",
            &[Step::EndTurn, Step::TimeOut],
            vec![resolved(id, Resolution::Withdrawn)],
            None,
            false,
        ),
    ];
    for (case, steps, events, turn, open) in cases {
        let expected = Played {
            refused: Vec::new(),
            events,
            turn,
            open,
        };
        let timed = question_with_fallback("q", Some("safe"));
        assert_eq!(play(&timed, steps), expected, "{case}");
    }
}

// Covers: holding a question stops its timeout once and tells clients;
// holding it again, or one without a timeout, tells nobody; a closed
// question cannot be held.
// Owner: daemon input requests.
#[test]
fn holding_tells_clients_only_when_it_stops_a_timeout() {
    let id = InputRequestId(0);
    let held = wire::SessionEvent::InputHeld { id };
    let timed = question_with_fallback("q", Some("safe"));
    let cases = [
        (
            "held",
            &timed,
            &[Step::Hold][..],
            Vec::new(),
            vec![held.clone()],
        ),
        (
            "held twice",
            &timed,
            &[Step::Hold, Step::Hold],
            Vec::new(),
            vec![held],
        ),
        (
            "without a timeout",
            &question("q"),
            &[Step::Hold],
            Vec::new(),
            Vec::new(),
        ),
        (
            "held after it timed out",
            &timed,
            &[Step::TimeOut, Step::Hold],
            vec![ErrorCode::InputNotOpen],
            vec![resolved(id, Resolution::TimedOut)],
        ),
    ];
    for (case, event, steps, refused, events) in cases {
        let played = play(event, steps);
        assert_eq!((played.refused, played.events), (refused, events), "{case}");
    }
}

/// `seconds` past `UNIX_EPOCH`, the tests' clock.
fn at(seconds: u64) -> std::time::SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn started(id: u64, deadline_ms: u64) -> wire::SessionEvent {
    wire::SessionEvent::InputTimeoutStarted {
        id: InputRequestId(id),
        deadline_ms,
    }
}

// Covers: a question with a timeout opened behind an older open request is
// queued, with no timer and its earliest deadline, until the requests
// before it close; then it gets its whole timeout from that moment, and a
// question queued behind it waits for it in turn.
// Owner: daemon input requests.
#[test]
fn a_queued_questions_clock_starts_when_it_reaches_the_front() {
    let mut inputs = Inputs::new(Some(QUESTION_TIMEOUT), FIRST);
    let (approval_id, _approval_turn) = open(&mut inputs, &approval(0));
    let (control, _turn) = mpsc::unbounded_channel();
    let mut queued = Vec::new();
    for asked in ["first", "second"] {
        inputs.note(
            Asker::Turn,
            &control,
            &question_with_fallback(asked, Some("safe")),
            at(0),
        );
        let request = opened(&mut inputs);
        queued.push(
            request
                .timeout
                .map(|timeout| (timeout.queued, timeout.deadline_ms)),
        );
    }
    assert_eq!(
        (queued, inputs.take_timeouts()),
        (vec![Some((true, 60_000)), Some((true, 60_000))], Vec::new()),
    );
    // A stray timer for a queued question answers nothing.
    inputs.time_out(InputRequestId(1));
    inputs.start_front_clock(at(5));
    assert_eq!(inputs.take_events(), Vec::new());

    inputs
        .answer(
            approval_id,
            InputAnswer::AllowOnce,
            /*fingerprint*/ None,
        )
        .unwrap();
    inputs.start_front_clock(at(10));
    assert_eq!(
        (inputs.take_events(), inputs.take_timeouts()),
        (
            vec![
                resolved(approval_id, Resolution::Answered),
                started(1, 70_000)
            ],
            vec![(InputRequestId(1), QUESTION_TIMEOUT)],
        ),
    );

    inputs.time_out(InputRequestId(1));
    inputs.start_front_clock(at(70));
    assert_eq!(
        (inputs.take_events(), inputs.take_timeouts()),
        (
            vec![
                resolved(InputRequestId(1), Resolution::TimedOut),
                started(2, 130_000)
            ],
            vec![(InputRequestId(2), QUESTION_TIMEOUT)],
        ),
    );
}

// Covers: however the request in front of a queued question closes, its
// clock starts then, unless the question closed with it or was held while
// queued, when it never starts.
// Owner: daemon input requests.
#[test]
fn a_queued_questions_clock_starts_however_the_front_closes() {
    let front = InputRequestId(0);
    let queued = InputRequestId(1);
    type Close = fn(&mut Inputs, &mpsc::UnboundedSender<TurnControl>);
    let cases: [(&str, Close, Vec<wire::SessionEvent>); 4] = [
        (
            "answered",
            |inputs, _| {
                inputs
                    .answer(
                        InputRequestId(0),
                        InputAnswer::AllowOnce,
                        /*fingerprint*/ None,
                    )
                    .unwrap();
            },
            vec![resolved(front, Resolution::Answered), started(1, 70_000)],
        ),
        (
            "withdrawn",
            |inputs, control| inputs.note(Asker::Turn, control, &approval_withdrawn(0), at(10)),
            vec![resolved(front, Resolution::Withdrawn), started(1, 70_000)],
        ),
        (
            "turn ended",
            |inputs, _| inputs.withdraw_turn(),
            vec![
                resolved(front, Resolution::Withdrawn),
                resolved(queued, Resolution::Withdrawn),
            ],
        ),
        (
            "held while queued",
            |inputs, _| {
                inputs.hold(InputRequestId(1)).unwrap();
                inputs
                    .answer(
                        InputRequestId(0),
                        InputAnswer::AllowOnce,
                        /*fingerprint*/ None,
                    )
                    .unwrap();
            },
            vec![
                wire::SessionEvent::InputHeld { id: queued },
                resolved(front, Resolution::Answered),
            ],
        ),
    ];
    for (case, close, expected) in cases {
        let mut inputs = Inputs::new(Some(QUESTION_TIMEOUT), FIRST);
        let (control, _turn) = mpsc::unbounded_channel();
        inputs.note(Asker::Turn, &control, &approval(0), at(0));
        inputs.note(
            Asker::Turn,
            &control,
            &question_with_fallback("q", Some("safe")),
            at(0),
        );
        inputs.take_events();
        close(&mut inputs, &control);
        inputs.start_front_clock(at(10));
        assert_eq!(inputs.take_events(), expected, "{case}");
    }
}

// Covers: a loaded session starts a queued question's clock as soon as the
// change that closed the request before it is made, so a later attach sees
// it running, and its timer then answers it at the deadline; a miss leaves
// the question queued forever, never expiring.
// Owner: daemon input requests (`LoadedSession::change_inputs`).
#[tokio::test]
async fn a_change_that_closes_the_front_starts_the_queued_clock() {
    use crate::app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                test_sessions::{load, Load},
                Sessions,
            },
        },
        pull_requests::ScriptedForge,
    };

    let (root, home) = (
        tempfile::TempDir::new().unwrap(),
        tempfile::TempDir::new().unwrap(),
    );
    let sessions = Sessions::new(
        std::sync::Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Busy).await;
    let (control, _turn) = mpsc::unbounded_channel();
    for event in [approval(0), question_with_fallback("q", Some("safe"))] {
        session.change_inputs(|inputs| {
            inputs.note(Asker::Turn, &control, &event, std::time::SystemTime::now());
        });
    }
    let queued = |session: &super::LoadedSession| {
        session
            .feed
            .attach(crate::app::daemon_host::sessions::feed::ResumeFrom::default())
            .inputs
            .iter()
            .find_map(|request| request.timeout.as_ref().map(|timeout| timeout.queued))
    };
    let before = queued(&session);
    // The session's timers run on the test's clock from here.
    tokio::time::pause();
    session
        .change_inputs(|inputs| {
            inputs.answer(
                InputRequestId(0),
                InputAnswer::AllowOnce,
                /*fingerprint*/ None,
            )
        })
        .unwrap();
    let started = queued(&session);
    let timeout = crate::config::QuestionnaireConfig::default()
        .expiry
        .duration()
        .expect("questions expire by default");
    // timing-ok: paused clock
    tokio::time::sleep(timeout + Duration::from_secs(1)).await;

    assert_eq!(
        (before, started, queued(&session)),
        (Some(true), Some(false), None)
    );
}

// Covers: a person's value keeps its secret ask open while the daemon
// stores it, refusing every other answer meanwhile, and names the secret to
// store; a store that fails leaves the ask open for another try; one that
// succeeds answers it, and only that it was stored reaches the turn. Any
// other request refuses a value and stays as it was; clients see the ask as
// the variable's name, never a value.
// Owner: daemon input requests.
#[test]
fn a_secret_ask_resolves_only_once_its_value_is_stored() {
    let mut inputs = Inputs::new(/*question_timeout*/ None, FIRST);
    let (asked, mut asked_turn) = mpsc::unbounded_channel();
    inputs.note(Asker::Turn, &asked, &secret(0), UNIX_EPOCH);
    let ask = opened(&mut inputs);
    let (question_id, _question_turn) = open(&mut inputs, &question("q"));

    let refused = code(inputs.begin_secret(question_id, /*fingerprint*/ None));
    let slot = inputs.begin_secret(ask.id, /*fingerprint*/ None).unwrap();
    let while_storing = (
        code(inputs.begin_secret(ask.id, /*fingerprint*/ None)),
        code(inputs.answer(ask.id, InputAnswer::Decline, /*fingerprint*/ None)),
    );
    inputs.end_secret(ask.id, /*stored*/ false);
    let after_failure = (inputs.take_events(), inputs.open.contains_key(&ask.id));
    inputs.begin_secret(ask.id, /*fingerprint*/ None).unwrap();
    // Answered once: an ask gone by then, as one its turn withdrew, joins
    // the person to no turn.
    let answered = [(); 2].map(|()| {
        let asker = inputs.end_secret(ask.id, /*stored*/ true);
        asker.map(|asker| asker.answer_waits_for())
    });
    inputs.send_answers();
    assert_eq!(answered, [Some(PersonWaits::NextTurn), None]);

    assert_eq!(
        (
            ask.ask,
            refused,
            slot,
            while_storing,
            after_failure,
            inputs.take_events(),
            inputs.open.keys().copied().collect::<Vec<_>>(),
            asked_turn.try_recv().ok(),
        ),
        (
            wire::Ask::SessionSecret(SessionSecretAsk::new("TOKEN", None)),
            Err(Some(ErrorCode::InvalidParams)),
            secret_target(),
            (
                Err(Some(ErrorCode::InvalidParams)),
                Err(Some(ErrorCode::InvalidParams)),
            ),
            (Vec::new(), true),
            vec![resolved(ask.id, Resolution::Answered)],
            vec![question_id],
            Some(TurnControl::AnswerSecret {
                id: SecretAskId::nth_for_tests(0),
                outcome: SecretOutcome::Given,
            }),
        )
    );
}

// Covers: a loaded session's input requests reach push as they change, the
// spell decided from the requests the feed has open: a request opened while
// push is off keeps the session waiting, so one more opened after push turns
// on starts no spell; answered while push is off, the next request after
// push is back on starts one and sends one notification of its kind, as
// nothing about the old spell is kept to go stale.
// Owner: daemon input requests -> push (`LoadedSession::change_inputs`).
#[tokio::test]
async fn an_approval_a_person_must_answer_reaches_push() {
    use std::sync::Arc;

    use crate::app::{
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                test_sessions::{load, Load},
                Sessions,
            },
        },
        pull_requests::ScriptedForge,
        push::Push,
    };

    let (root, home) = (
        tempfile::TempDir::new().unwrap(),
        tempfile::TempDir::new().unwrap(),
    );
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let session = load(&sessions, &root, Load::Busy).await;
    let push = Arc::new(Push::default());
    session.link_push(
        Arc::clone(&push),
        Arc::new(crate::app::daemon_host::sessions::test_push::OneDevice),
        Duration::ZERO,
    );
    let (control, _turn) = mpsc::unbounded_channel();
    let open = |id: u64| {
        session.change_inputs(|inputs| {
            inputs.note(
                Asker::Turn,
                &control,
                &approval(id),
                std::time::SystemTime::now(),
            );
        });
    };
    let answer = |id: u64| {
        session
            .change_inputs(|inputs| {
                inputs.answer(
                    InputRequestId(id),
                    InputAnswer::AllowOnce,
                    /*fingerprint*/ None,
                )
            })
            .unwrap();
    };
    let recording = crate::app::daemon_host::sessions::test_push::recording();

    // While 0, opened with push off, waits, a request opening later in the
    // spell starts none, as the feed decides it: asked directly, so the
    // check needs no clock. `Inputs` numbers 0, then 1 for the next.
    open(0);
    push.set(Some(Arc::clone(&recording) as _));
    let later = wire::InputRequest {
        id: InputRequestId(99),
        ask: wire::Ask::Approval(wire::ApprovalAsk {
            source: wire::ApprovalSource::Rho,
            operation: wire::Operation::Network { url: None },
            reason: String::new(),
        }),
        tool_call: None,
        timeout: None,
        asker: wire::InputAsker::Turn,
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    let started = session
        .feed
        .publish_inputs([wire::SessionEvent::InputRequested {
            request: Box::new(later),
        }]);
    assert_eq!(started, None, "no spell starts while 0 waits");
    session.feed.publish([wire::SessionEvent::InputResolved {
        id: InputRequestId(99),
        resolution: Resolution::Withdrawn,
    }]);
    answer(0);
    // 1 opens with push on, then push turns off and 1 is answered inside its
    // grace, so it sends nothing; back on, the next spell pushes, and only it.
    open(1);
    push.set(None);
    answer(1);
    push.set(Some(Arc::clone(&recording) as _));
    open(2);
    tokio::time::timeout(Duration::from_secs(10), recording.notify.notified())
        .await
        .expect("the new spell's push is sent");
    let sent = recording.sent.lock().unwrap().clone();
    let [body] = sent.as_slice() else {
        panic!("one push, not {sent:?}");
    };
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["aps"]["category"], "rho.approval");
}
