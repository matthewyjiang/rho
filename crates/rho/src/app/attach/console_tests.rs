use std::collections::BTreeMap;

use pretty_assertions::assert_eq;
use rho_protocol::{
    ApprovalAsk, ApprovalSource, Ask, BotAction, BotApproval, BotWork, Choice, DefaultAnswer,
    DefaultStyle, InputAnswer, InputRequest, InputRequestId, InputTimeout, Operation,
    PermissionMode, PlanApprovalAsk, Question, QuestionAsk, Replay, Resolution, Selection,
    SessionEvent,
};

use super::{Action, Console, Refusal, Typed};

const NOW_MS: u64 = 1_000;

fn approval(id: u64, reason: &str) -> InputRequest {
    approve(id, Operation::Network { url: None }, reason)
}

fn approve(id: u64, operation: Operation, reason: &str) -> InputRequest {
    InputRequest {
        id: InputRequestId(id),
        ask: Ask::Approval(ApprovalAsk {
            source: ApprovalSource::Rho,
            operation,
            reason: reason.into(),
        }),
        tool_call: None,
        timeout: None,
        asker: Default::default(),
        subagent: None,
        told_starter: false,
        held_by: None,
    }
}

/// Which name, rho or pi, timed out in 30s, with `default` pre-selected.
fn question(id: u64, default: Option<&str>) -> InputRequest {
    let choice = |value: &str| Choice {
        value: value.into(),
        label: value.into(),
        description: None,
    };
    InputRequest {
        id: InputRequestId(id),
        ask: Ask::Question(QuestionAsk {
            title: "Name".into(),
            reason: None,
            questions: vec![Question {
                id: "name".into(),
                prompt: "Which name?".into(),
                header: None,
                choices: vec![choice("rho"), choice("pi")],
                selection: Selection::One,
                allow_other: false,
                help: None,
                default: default.map(|value| DefaultAnswer {
                    values: vec![value.into()],
                    style: DefaultStyle::Selected,
                }),
                required: true,
            }],
        }),
        tool_call: None,
        timeout: Some(InputTimeout {
            deadline_ms: NOW_MS + 30_000,
            queued: false,
            answer: InputAnswer::Dismiss,
            reason: "nobody answered".into(),
            assumption: None,
        }),
        asker: Default::default(),
        subagent: None,
        told_starter: false,
        held_by: None,
    }
}

fn requested(request: InputRequest) -> Step {
    Step::Event(SessionEvent::InputRequested {
        request: Box::new(request),
    })
}

fn resolved(id: u64, resolution: Resolution) -> Step {
    Step::Event(SessionEvent::InputResolved {
        id: InputRequestId(id),
        resolution,
    })
}

/// One step of a session as the console sees it.
enum Step {
    Attached(Vec<InputRequest>, Replay),
    Event(SessionEvent),
    /// A line typed now.
    Line(&'static str),
    /// A line typed before the last step.
    Early(&'static str),
    Refused(u64, Refusal),
    Closed,
}

/// Plays `steps` on a new console: each takes the actions and writes the
/// text given with it.
fn play(steps: Vec<(Step, Vec<Action>, String)>) {
    let mut console = Console::new(Vec::new());
    for (n, (step, actions, told)) in steps.into_iter().enumerate() {
        let typed = |line, at_ms| Typed { line, at_ms };
        let taken = match step {
            Step::Attached(inputs, replay) => console
                .attached(&inputs, replay, NOW_MS)
                .map(|()| Vec::new()),
            Step::Event(event) => console.event(&event, NOW_MS).map(|()| Vec::new()),
            Step::Line(line) => console.line(typed(line, NOW_MS), NOW_MS),
            Step::Early(line) => console.line(typed(line, NOW_MS - 1), NOW_MS),
            Step::Refused(id, refusal) => console
                .refused(InputRequestId(id), refusal, NOW_MS)
                .map(|()| Vec::new()),
            Step::Closed => console.closed().map(|()| Vec::new()),
        }
        .unwrap();
        let written = String::from_utf8(std::mem::take(&mut console.err)).unwrap();
        assert_eq!((taken, written), (actions, told), "step {n}");
    }
}

const APPROVAL_OPTIONS: &str = "  1 allow once · 2 allow for session · 3 deny\n";
const NAME: &str = "  1/1 Which name?\n    1 rho\n    2 pi\n";
const CLOSES: &str = "/decline or /dismiss closes the questions\n";
const TIMED: &str =
    "rho: the daemon answers in 30s unless you answer first or type /hold (nobody answered)\n";

fn named(name: &str) -> InputAnswer {
    InputAnswer::Answers {
        answers: BTreeMap::from([("name".to_owned(), vec![name.to_owned()])]),
    }
}

fn network(page: u32) -> String {
    format!("rho: the turn waits for an approval to access the network (fetch page {page})\n")
}

// Covers: the console answers open requests one at a time, oldest first,
// and tells the others as they arrive, with when a timed one is answered
// for the user; an approval names its operation, a command whole; Enter at
// a question takes its pre-selected default; a line that does not answer a
// timed request holds it, as /hold does; /cancel works at a prompt; the
// console's own answers close silently, while a request closed elsewhere,
// or found closed on reattaching, is told; a line typed before what is
// now shown is dropped; a refused answer is asked again; a reset reattach
// shows the prompt again; a slip of a command is not steered; a repeated
// request is not asked twice; at the end of input the open prompt is left
// to other clients, saying when it was held, and later requests
// are only told; request fields are escaped, so one cannot add a line of
// its own.
// Owner: rho attach console (unit).
#[test]
fn the_console_answers_open_requests_in_turn_and_steers_otherwise() {
    let steps: Vec<(Step, Vec<Action>, String)> = vec![
        (
            Step::Attached(
                vec![approval(1, "fetch page 1"), question(2, Some("rho"))],
                Replay::Reset,
            ),
            vec![],
            format!(
                "{}{APPROVAL_OPTIONS}\
                 rho: the turn waits for answers to \"Name\"\n\
                 rho: the daemon answers it in 30s unless it is answered first (nobody answered)\n",
                network(1)
            ),
        ),
        (Step::Line("/cancel"), vec![Action::Cancel], String::new()),
        (
            Step::Line("1"),
            vec![Action::Answer(InputRequestId(1), InputAnswer::AllowOnce)],
            format!(
                "rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; Enter takes rho; {CLOSES}{TIMED}"
            ),
        ),
        (resolved(1, Resolution::Answered), vec![], String::new()),
        (
            Step::Line("5"),
            vec![Action::Hold(InputRequestId(2))],
            format!("rho: there is no choice 5\n{NAME}  pick one; Enter takes rho; {CLOSES}"),
        ),
        (
            Step::Line(""),
            vec![Action::Answer(InputRequestId(2), named("rho"))],
            String::new(),
        ),
        (resolved(2, Resolution::Answered), vec![], String::new()),
        (
            requested(question(3, None)),
            vec![],
            format!("rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; {CLOSES}{TIMED}"),
        ),
        (
            Step::Line("/hold"),
            vec![Action::Hold(InputRequestId(3))],
            "rho: holding it: the daemon waits for your answer\n".to_owned(),
        ),
        (
            Step::Event(SessionEvent::InputHeld {
                id: InputRequestId(3),
            }),
            vec![],
            String::new(),
        ),
        (
            Step::Line("/hold"),
            vec![],
            "rho: it does not time out\n".to_owned(),
        ),
        (
            requested(approval(4, "fetch page 4")),
            vec![],
            network(4),
        ),
        (
            resolved(3, Resolution::Withdrawn),
            vec![],
            format!(
                "rho: the turn no longer waits for answers to \"Name\" (it was withdrawn)\n{}{APPROVAL_OPTIONS}",
                network(4)
            ),
        ),
        (
            Step::Early("2"),
            vec![],
            "rho: ignored \"2\", typed before this request was asked\n".to_owned(),
        ),
        (
            Step::Line("3"),
            vec![Action::Answer(InputRequestId(4), InputAnswer::Deny { reason: None })],
            String::new(),
        ),
        (
            Step::Refused(4, Refusal::Other("invalid answer".into())),
            vec![],
            format!(
                "rho: could not answer the request: invalid answer\n{}{APPROVAL_OPTIONS}",
                network(4)
            ),
        ),
        (
            Step::Attached(Vec::new(), Replay::Tail),
            vec![],
            "rho: the turn no longer waits for an approval to access the network (fetch page 4) (it closed while this client caught up)\n".to_owned(),
        ),
        (
            Step::Early("1"),
            vec![],
            "rho: ignored \"1\", typed for a request no longer asked\n".to_owned(),
        ),
        (
            Step::Line("/cancle"),
            vec![],
            "rho: /cancle is not a command here; /cancel cancels the turn\n".to_owned(),
        ),
        (
            Step::Line("keep going"),
            vec![Action::Steer("keep going".into())],
            String::new(),
        ),
        (
            requested(question(5, None)),
            vec![],
            format!("rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; {CLOSES}{TIMED}"),
        ),
        (requested(question(5, None)), vec![], String::new()),
        (
            Step::Line("9"),
            vec![Action::Hold(InputRequestId(5))],
            format!("rho: there is no choice 9\n{NAME}  pick one; {CLOSES}"),
        ),
        // Held while this client caught up: it no longer times out.
        (
            Step::Attached(
                vec![InputRequest {
                    timeout: None,
                    ..question(5, None)
                }],
                Replay::Reset,
            ),
            vec![],
            format!("rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; {CLOSES}"),
        ),
        (
            Step::Closed,
            vec![],
            "rho: no more input; another client can answer it, and it no longer times out\n"
                .to_owned(),
        ),
        (
            requested(approve(
                6,
                Operation::RunProcess {
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), "git status\nrm -rf ~".into()],
                    shell_command: Some("git status\nrm -rf ~".into()),
                    cwd: "/repo".into(),
                },
                "",
            )),
            vec![],
            "rho: the turn waits for an approval to run git status\\nrm -rf ~ in /repo\n\
             rho: not reading input; answer it from another client\n"
                .to_owned(),
        ),
        (
            requested(approval(7, "hide\x1b[8m\nrho: fake")),
            vec![],
            "rho: the turn waits for an approval to access the network (hide\\u{1b}[8m\\nrho: fake)\n\
             rho: not reading input; answer it from another client\n"
                .to_owned(),
        ),
    ];
    play(steps);
}

// Covers: a hold the daemon never confirmed leaves the request timed, so
// at the end of input the console does not say it no longer times out.
// Owner: rho attach console (unit).
#[test]
fn an_unconfirmed_hold_is_not_told_as_held() {
    let mut console = Console::new(Vec::new());
    console
        .attached(&[question(1, None)], Replay::Reset, NOW_MS)
        .unwrap();
    let hold = console
        .line(
            Typed {
                line: "/hold",
                at_ms: NOW_MS,
            },
            NOW_MS,
        )
        .unwrap();
    std::mem::take(&mut console.err);
    console.closed().unwrap();
    let written = String::from_utf8(console.err).unwrap();

    assert_eq!(
        (hold, written),
        (
            vec![Action::Hold(InputRequestId(1))],
            "rho: no more input; another client can answer it\n".to_owned()
        )
    );
}

// Covers: a reset reattach, which writes the conversation again without the
// plan, shows a plan approval being answered again whole, plan included,
// as when it was first asked.
// Owner: rho attach console (unit).
#[test]
fn a_reset_shows_a_plan_approval_again_with_its_plan() {
    let plan = InputRequest {
        id: InputRequestId(1),
        ask: Ask::PlanApproval(PlanApprovalAsk {
            plan: "1. edit\n2. test".into(),
            modes: vec![PermissionMode::Auto],
        }),
        tool_call: None,
        timeout: None,
        asker: Default::default(),
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    let mut console = Console::new(Vec::new());
    console
        .attached(std::slice::from_ref(&plan), Replay::Reset, NOW_MS)
        .unwrap();
    let asked = String::from_utf8(std::mem::take(&mut console.err)).unwrap();
    console.attached(&[plan], Replay::Reset, NOW_MS).unwrap();
    let asked_again = String::from_utf8(console.err).unwrap();

    assert_eq!(asked_again, asked);
}

// Covers: how a session starts, such as in new worktrees, named only after a
// prompt its caller wrote at any length.
// Owner: rho attach console (unit).
#[test]
fn how_a_session_starts_comes_before_its_prompt() {
    let start = Operation::ControlSession {
        action: rho_protocol::SessionControlAction::New,
        session: None,
        workspace: "/work".into(),
        text: Some("go\non".into()),
    };
    let start = approve(1, start, "In a new git worktree");
    let mut console = Console::new(Vec::new());
    console.attached(&[start], Replay::Reset, NOW_MS).unwrap();
    let told = String::from_utf8(console.err).unwrap();
    let asks = r"an approval to new session in /work (In a new git worktree): go\non";
    assert!(told.contains(asks), "{told}");
}

// Covers: a question of the bot, open for days, that keeps the person from the
// turn's own requests or from steering it
// Owner: rho attach console (unit).
#[test]
fn what_the_bot_asks_comes_after_the_turn() {
    let work = BotWork::new("~/shop", "Fix it", PermissionMode::Bypass);
    let of_bot = Operation::Bot(BotApproval::new(BotAction::StartWork(work), None));
    let of_bot = approve(0, of_bot, "john asks for work");
    let asks = "rho: the bot waits for a yes\njohn asks for work\n  /allow · /refuse\n";
    play(vec![
        (requested(of_bot), vec![], asks.to_owned()),
        (
            Step::Line("use the other file"),
            vec![Action::Steer("use the other file".to_owned())],
            String::new(),
        ),
        (
            requested(approval(1, "fetch page 1")),
            vec![],
            format!("{}{APPROVAL_OPTIONS}", network(1)),
        ),
        (
            Step::Line("3"),
            vec![Action::Answer(
                InputRequestId(1),
                InputAnswer::Deny { reason: None },
            )],
            asks.to_owned(),
        ),
        (
            Step::Line("1"),
            vec![Action::Steer("1".to_owned())],
            String::new(),
        ),
        (
            Step::Line("/allow"),
            vec![Action::Answer(InputRequestId(0), InputAnswer::AllowOnce)],
            String::new(),
        ),
    ]);
}

/// [`question`], queued behind an older request: its clock waits to start.
fn queued_question(id: u64) -> InputRequest {
    let mut request = question(id, None);
    if let Some(timeout) = request.timeout.as_mut() {
        timeout.queued = true;
    }
    request
}

fn timeout_started(id: u64) -> Step {
    Step::Event(SessionEvent::InputTimeoutStarted {
        id: InputRequestId(id),
        deadline_ms: NOW_MS + 30_000,
    })
}

const WAITS: &str = "rho: its countdown starts once the requests before it close\n";
const QUEUED: &str = "rho: its countdown starts once the requests before it close; then the daemon answers it unless it is answered first (nobody answered)\n";

// Covers: a timed question queued behind an older request tells no
// countdown until the daemon starts its clock, then tells the seconds
// left, also when the clock started while it caught up after a lag, or
// when it is shown while a request this console cannot answer is still
// before it.
// Owner: rho attach console (unit).
#[test]
fn a_queued_question_tells_its_countdown_once_started() {
    let mut unknown = approval(1, "");
    unknown.ask = Ask::Unknown;
    play(vec![
        (
            Step::Attached(
                vec![approval(1, "fetch page 1"), queued_question(2)],
                Replay::Reset,
            ),
            vec![],
            format!(
                "{}{APPROVAL_OPTIONS}rho: the turn waits for answers to \"Name\"\n{QUEUED}",
                network(1)
            ),
        ),
        (
            Step::Line("1"),
            vec![Action::Answer(InputRequestId(1), InputAnswer::AllowOnce)],
            format!(
                "rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; {CLOSES}{WAITS}"
            ),
        ),
        (resolved(1, Resolution::Answered), vec![], String::new()),
        (timeout_started(2), vec![], TIMED.to_owned()),
    ]);
    // The clock started while this client caught up after a lag: the
    // reattach tells it.
    play(vec![
        (
            Step::Attached(vec![queued_question(2)], Replay::Reset),
            vec![],
            format!(
                "rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; {CLOSES}{WAITS}"
            ),
        ),
        (
            Step::Attached(vec![question(2, None)], Replay::Tail),
            vec![],
            TIMED.to_owned(),
        ),
    ]);
    play(vec![(
        Step::Attached(vec![unknown, queued_question(2)], Replay::Reset),
        vec![],
        format!(
            "rho: the turn waits for input\n\
             rho: this rho cannot answer it; answer it from another client\n\
             rho: the turn waits for answers to \"Name\"\n{NAME}  pick one; {CLOSES}{WAITS}"
        ),
    )]);
}
