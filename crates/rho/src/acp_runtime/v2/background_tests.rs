use super::*;
use pretty_assertions::assert_eq;

fn state(running: bool, listed: &[&str]) -> v2::StateUpdate {
    let background = listed
        .iter()
        .map(|id| v2::BackgroundWork::Terminal(v2::BackgroundTerminal::new(id.to_string())))
        .collect::<Vec<_>>();
    if running {
        v2::StateUpdate::Running(v2::RunningStateUpdate::new().background(background))
    } else {
        v2::StateUpdate::Idle(v2::IdleStateUpdate::new().background(background))
    }
}

// Covers: after the prompted turn, the run keeps the agent while work is
// listed, up to the budget from the turn's end; once an item ended, it waits
// for the turn that reports it, which settles it; and a run with no
// background work ends at its idle. Sequences as claude-agent-acp 0.114.0
// sent them.
// Owner: v2 background-work keeping (pure).
#[test]
fn the_run_keeps_the_agent_while_background_work_may_report() {
    let start = Instant::now();
    let budget = start + BACKGROUND_BUDGET;
    let follow_up = start + FOLLOW_UP_WAIT;
    // (case, states before the idle the run decides at, its decision)
    let cases = [
        ("no background work", vec![state(true, &[])], None),
        (
            "a command still runs",
            vec![state(true, &["toolu_1"]), state(false, &["toolu_1"])],
            Some(budget),
        ),
        (
            "the command ended: its report is owed",
            vec![state(true, &["toolu_1"]), state(false, &[])],
            Some(follow_up),
        ),
        (
            "an item ended mid-turn: its report is owed too",
            vec![
                state(true, &["toolu_1"]),
                state(true, &[]),
                state(false, &[]),
            ],
            Some(follow_up),
        ),
        (
            "the turn that reports it settled it",
            vec![
                state(true, &["toolu_1"]),
                state(false, &[]),
                state(true, &[]),
                state(false, &[]),
            ],
            None,
        ),
    ];
    for (case, states, expected) in cases {
        let mut background = Background::default();
        for state in &states {
            background.observe(state);
        }
        assert_eq!(background.idle(start), expected, "{case}");
    }
}

// Covers: the budget counts from the prompted turn's end, not from each
// later idle, and names what still ran when it trips: a turn the agent
// started, and each listed item; a missed follow-up is not a budget trip.
// Owner: v2 background-work keeping (pure).
#[test]
fn the_budget_names_what_still_ran() {
    let start = Instant::now();
    let mut background = Background::default();
    background.observe(&state(false, &["toolu_1"]));
    background.idle(start);
    background.observe(&state(true, &["toolu_1"]));
    let later = start + Duration::from_secs(60);
    background.observe(&state(false, &["toolu_1"]));
    assert_eq!(background.idle(later), Some(start + BACKGROUND_BUDGET));
    background.observe(&state(true, &["toolu_1"]));
    assert_eq!(
        background.expired(start + BACKGROUND_BUDGET),
        Expired::Budget {
            still: vec![
                "a turn the agent started on its own".to_owned(),
                "command toolu_1".to_owned()
            ]
        }
    );

    let mut owed = Background::default();
    owed.observe(&state(true, &["toolu_1"]));
    owed.observe(&state(false, &[]));
    let deadline = owed.idle(start).unwrap();
    assert_eq!(owed.expired(deadline), Expired::NoFollowUp);
}
