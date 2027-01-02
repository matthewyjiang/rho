use std::{collections::HashMap, path::PathBuf, time::Duration};

use crossterm::event::{MouseButton, MouseEventKind};
use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, Terminal};
use rho_protocol::{
    AgentRuntime, Ask, ChildInfo, ChildRole, InputAsker, InputRequest, InputRequestId, JobId,
    JobKind, JobLive, JobState, JobSummary, JobWaiting, ModelRef, SessionId,
};

use super::started_session;
use crate::tui::{agent_rail::RailState, tests::test_app, ComposerMode};

const NOW: u64 = 1_000;

fn job(state: JobState) -> JobSummary {
    JobSummary {
        id: JobId::new("job"),
        kind: JobKind::Session,
        state,
        workspace: PathBuf::from("/work"),
        parent: Some(JobId::new("parent")),
        parent_address: None,
        started_by_machine: None,
        session: Some(SessionId::new("5054a7c5-68a7-4d13-8a3e-0f6d944aa81b")),
        run: None,
        workflow_run: None,
        result_pending: false,
        created_at: 0,
        updated_at: NOW - 4,
        error: None,
        queue: None,
        live: None,
        grant: None,
        grant_limit: None,
        worktree: None,
        worktree_stale: false,
        child: Some(ChildInfo::new(ChildRole::Started).running_as("default", AgentRuntime::Rho)),
        seen: Default::default(),
        prompted_by: None,
        waiting: None,
        agent: None,
        engine: None,
        title: None,
        bot_channel: None,
    }
}

fn live(turn_ms: Option<u64>) -> JobLive {
    JobLive {
        background: Vec::new(),
        title: Some("Bench the parser".into()),
        model: ModelRef {
            provider: "xai".into(),
            model: "grok-fixture".into(),
        },
        turn_elapsed_ms: turn_ms,
        usage: None,
        activity: None,
        inputs: Vec::new(),
    }
}

// Covers: a started session's rail row says what its job is doing: queued,
// working, waiting on a person (its own request or a question its subagent
// asked, or something on its surfaces after its turn failed), asking its
// parent (a question the daemon gave the session that started it), starting (opened moments ago, its first turn not begun yet),
// resting idle (it changed since it opened, or opened long ago), or how its
// turn ended; it keeps the time its
// turn ran once the turn ends, and a queued turn's time is how long it has
// waited. It is named as the list of sessions names it: by its agent unless that is the
// default, then its title, else its id; a job with no session has no row.
// Owner: daemon agent rail (pure row).
#[test]
fn a_started_sessions_row_says_what_its_job_is_doing() {
    let asked = JobLive {
        // A question its subagent asked, while its own turn runs.
        inputs: vec![InputRequest {
            id: InputRequestId(1),
            ask: Ask::Unknown,
            tool_call: None,
            timeout: None,
            asker: InputAsker::Subagent,
            subagent: None,
            told_starter: false,
            held_by: None,
        }],
        ..live(Some(9_000))
    };
    let told = JobLive {
        inputs: vec![InputRequest {
            id: InputRequestId(2),
            ask: Ask::Unknown,
            tool_call: None,
            timeout: None,
            asker: InputAsker::Turn,
            subagent: None,
            told_starter: true,
            held_by: None,
        }],
        ..live(Some(7_000))
    };
    let jobs = [
        JobSummary {
            live: Some(live(Some(12_000))),
            ..job(JobState::Running)
        },
        JobSummary {
            live: Some(asked),
            ..job(JobState::Running)
        },
        // Idle since it changed (its conversation moved): it rests, and the
        // time the last list gave stays.
        job(JobState::Idle),
        // Opened moments ago, its first turn not begun: it is starting, with
        // no turn time yet.
        JobSummary {
            session: Some(SessionId::new("0f6d944a-68a7-4d13-8a3e-5054a7c5aa81")),
            created_at: NOW - 2,
            updated_at: NOW - 2,
            ..job(JobState::Idle)
        },
        // Opened long ago and never prompted: it rests.
        JobSummary {
            session: Some(SessionId::new("0f6d944a-68a7-4d13-8a3e-5054a7c5aa81")),
            created_at: NOW - 30,
            updated_at: NOW - 30,
            ..job(JobState::Idle)
        },
        job(JobState::Queued),
        JobSummary {
            child: Some(
                ChildInfo::new(ChildRole::Started)
                    .running_as("claude-cli", AgentRuntime::ClaudeCli),
            ),
            ..job(JobState::Failed)
        },
        job(JobState::Interrupted),
        JobSummary {
            live: Some(told),
            ..job(JobState::WaitingForInput)
        },
        JobSummary {
            waiting: Some(JobWaiting::new(/*count*/ 2, /*newest_at_ms*/ 9)),
            ..job(JobState::Failed)
        },
        JobSummary {
            session: None,
            ..job(JobState::Running)
        },
    ];
    let mut times = HashMap::new();
    let rows: Vec<_> = jobs
        .iter()
        .map(|job| {
            started_session(job, &mut times, NOW)
                .map(|row| (row.agent, row.title, row.state, row.elapsed))
        })
        .collect();
    let row = |agent: Option<&str>, title: &str, state, secs: Option<u64>| {
        Some((
            agent.map(str::to_owned),
            title.to_owned(),
            state,
            secs.map(Duration::from_secs),
        ))
    };

    assert_eq!(
        rows,
        [
            row(None, "Bench the parser", RailState::Working, Some(12)),
            row(None, "Bench the parser", RailState::NeedsInput, Some(9)),
            row(None, "session 5054a7c5", RailState::Idle, Some(9)),
            row(None, "session 0f6d944a", RailState::Starting, None),
            row(None, "session 0f6d944a", RailState::Idle, None),
            row(None, "session 5054a7c5", RailState::Queued, Some(4)),
            row(
                Some("Claude Code"),
                "session 5054a7c5",
                RailState::Failed,
                Some(9)
            ),
            row(None, "session 5054a7c5", RailState::Stopped, Some(9)),
            row(None, "Bench the parser", RailState::AsksSession, Some(7)),
            row(None, "session 5054a7c5", RailState::NeedsInput, Some(7)),
            None,
        ]
    );
}

// Covers: a click on the row finished children fold into opens `/attach`
// with those children shown, not the running ones only.
// Owner: daemon agent rail (unit seam; the row leaves the rail on real time,
// so a PTY scenario would race its click against that)
#[test]
fn a_click_on_the_finished_row_opens_attach_on_finished_children() {
    let mut app = test_app();
    // No workspace, so `/attach` lists no runs from this machine's rho home.
    app.info.runtime.cwd = PathBuf::new();
    let finished = job(JobState::Idle);
    app.show_started_sessions(&[&finished], /*starter*/ None, NOW);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let area = terminal.get_frame().area();
    terminal.draw(|frame| app.draw(frame)).unwrap();
    let row = app.frame_context(area).layout.agents;

    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle_mouse_event(kind, row.x + 1, row.y, &mut terminal)
            .unwrap();
    }

    let ComposerMode::Picker(picker) = app.input_ui.composer() else {
        panic!("the click opened no picker");
    };
    assert!(picker.is_attach_agent());
    let listed: Vec<_> = picker
        .items
        .iter()
        .map(|item| item.value.as_str())
        .collect();
    assert_eq!(listed, [finished.session.as_ref().unwrap().as_str()]);
}
