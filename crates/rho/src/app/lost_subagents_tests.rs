use pretty_assertions::assert_eq;
use rho_sdk::SessionId;

use super::{cut_off_prompt, LostSubagent, SubagentEnd};
use crate::{
    agent::AgentRuntime,
    subagent::{RecordedRuntime, RunState, RunStatus},
    tools::notification_format::MODEL_NOTIFICATION_BYTES,
};

fn lost(run: &str, end: SubagentEnd) -> LostSubagent {
    LostSubagent {
        run: run.into(),
        task: "review".into(),
        session: None,
        held: false,
        end,
        status: RunStatus::default(),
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
        assert_eq!(
            lost("a1b2c3", recorded).with_status(status).end,
            end,
            "{recorded:?}, {state:?}"
        );
    }
}

// Covers: the notice names each subagent the daemon's end cut off, the session
// of one that can go on, and none for one on another runtime, whose session
// holds no conversation rho can continue; it leaves finished ones to their
// result, and stays in its budget, saying how many it left out.
// Owner: lost subagents.
#[test]
fn the_notice_names_what_can_go_on() {
    let session = SessionId::new();
    let on = |run: &str, runtime| LostSubagent {
        session: Some(session.clone()),
        status: RunStatus {
            runtime: Some(RecordedRuntime::Known(runtime)),
            ..RunStatus::default()
        },
        ..lost(run, SubagentEnd::ByDaemon)
    };
    let subagents = [
        on("aaaaaa", AgentRuntime::Rho),
        on("bbbbbb", AgentRuntime::ClaudeCli),
        lost("cccccc", SubagentEnd::OutOfSight),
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
