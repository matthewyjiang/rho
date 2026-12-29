use pretty_assertions::assert_eq;
use rho_sdk::SessionId;

use super::{cut_off_prompt, LostSubagent, SavedRun, SubagentEnd};
use crate::tools::notification_format::MODEL_NOTIFICATION_BYTES;
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    subagent::{RecordedRuntime, RunState, RunStatus},
};

fn lost(run: &str, end: SubagentEnd) -> LostSubagent {
    LostSubagent {
        run: run.into(),
        task: "review".into(),
        session: None,
        held: false,
        end,
        saved: None,
    }
}

fn saved(status: RunStatus) -> SavedRun {
    SavedRun {
        status,
        file: "/runs/result.json".into(),
    }
}

/// A subagent the daemon ended, of `runtime`, recorded under `session`.
fn on(run: &str, runtime: AgentRuntime, session: &SessionId) -> LostSubagent {
    LostSubagent {
        session: Some(session.clone()),
        saved: Some(saved(RunStatus {
            runtime: Some(RecordedRuntime::Known(runtime)),
            ..RunStatus::default()
        })),
        ..lost(run, SubagentEnd::ByDaemon)
    }
}

// Covers: what a subagent's run wrote of itself decides how it ended when the
// daemon died before it noted that, so a parent isn't told to start again one
// that had finished; and a stop somebody asked for is not the daemon's.
// Owner: lost subagents.
#[test]
fn a_runs_own_word_decides_how_it_ended() {
    use RunState::{Error, Ok, Running, Stopped};
    use SubagentEnd::{ByDaemon, Finished, OutOfSight};

    // (as the daemon recorded it, as the run wrote, how it ended)
    let cases = [
        (OutOfSight, Running, OutOfSight),
        (OutOfSight, Ok, Finished(Ok)),
        (OutOfSight, Error, Finished(Error)),
        (OutOfSight, Stopped, ByDaemon),
        (ByDaemon, Stopped, ByDaemon),
        (ByDaemon, Ok, Finished(Ok)),
        (Finished(Stopped), Stopped, Finished(Stopped)),
        (Finished(Ok), Ok, Finished(Ok)),
    ];
    for (recorded, state, end) in cases {
        let status = RunStatus {
            state,
            ..RunStatus::default()
        };
        let mut subagent = lost("a1b2c3", recorded);
        subagent.set_saved(saved(status));
        assert_eq!(subagent.end, end, "{recorded:?}, {state:?}");
    }
}

// Covers: the notice names each subagent the daemon's end cut off, the session
// of one that can go on, and none for one on another runtime, whose session
// holds no conversation rho can continue, or one whose runtime nothing says;
// it leaves finished ones to their result.
// Owner: lost subagents.
#[test]
fn the_notice_names_what_can_go_on() {
    let session = SessionId::new();
    let subagents = [
        on("aaaaaa", AgentRuntime::Rho, &session),
        on("bbbbbb", AgentRuntime::ClaudeCli, &session),
        LostSubagent {
            saved: None,
            ..on("cccccc", AgentRuntime::Rho, &session)
        },
        lost("dddddd", SubagentEnd::Finished(RunState::Ok)),
    ];
    let prompt = cut_off_prompt(&subagents.iter().collect::<Vec<_>>()).unwrap();
    let entries: Vec<_> = prompt
        .split("\n\n")
        .filter(|paragraph| paragraph.starts_with("agent "))
        .collect();
    assert_eq!(
        entries,
        [
            &format!("agent aaaaaa (agent)\ntask: review\nsession: {session}"),
            "agent bbbbbb (agent)\ntask: review",
            "agent cccccc (agent)\ntask: review",
        ],
        "{prompt}"
    );
    assert_eq!(cut_off_prompt(&[&subagents[3]]), None);
}

// Covers: a finished run's notice says where all of its result is, which the
// notice may cut: the session of Rho's own runs, the run's file for others;
// or that it could not be read, so that no result reads as an empty one.
// Owner: lost subagents.
#[test]
fn a_finished_run_says_where_its_whole_result_is() {
    let session = SessionId::new();
    let kept_in = |runtime| on("aaaaaa", runtime, &session).kept_in();
    assert_eq!(
        (kept_in(AgentRuntime::Rho), kept_in(AgentRuntime::ClaudeCli)),
        (
            format!("session: {session}"),
            "result file: /runs/result.json".to_owned(),
        )
    );
    let mut unread = on("aaaaaa", AgentRuntime::Rho, &session);
    unread.saved = None;
    assert_eq!(
        unread.kept_in(),
        format!("its result could not be read; `sessions read` may show it in {session}")
    );
}

// Covers: the notice stays in its budget however many subagents were lost, and
// says how many it left out.
// Owner: lost subagents.
#[test]
fn the_notice_stays_in_its_budget() {
    let many = vec![lost("eeeeee", SubagentEnd::ByDaemon); 1_000];
    let prompt = cut_off_prompt(&many.iter().collect::<Vec<_>>()).unwrap();
    let named = prompt.matches("agent eeeeee").count();
    let left_out: usize = prompt
        .lines()
        .find_map(|line| line.strip_prefix("... ")?.split(' ').next()?.parse().ok())
        .unwrap();
    assert_eq!(
        (prompt.len() <= MODEL_NOTIFICATION_BYTES, named + left_out),
        (true, many.len())
    );
}
