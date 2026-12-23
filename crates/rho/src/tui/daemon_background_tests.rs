use pretty_assertions::assert_eq;
use rho_protocol::{
    BackgroundItem, BackgroundStatus, BackgroundWork, EndedBackgroundWork, SessionId,
};

use super::{LiveFacts, SessionBackground, WorkId, WorkKind, WorkState};

const NOW: u64 = 1_000;

fn process(id: &str, status: BackgroundStatus, exit_code: Option<i32>) -> BackgroundWork {
    BackgroundWork {
        item: BackgroundItem::Process { id: id.into() },
        title: id.into(),
        status,
        exit_code,
    }
}

fn subagent(run: &str, session: Option<&str>, status: BackgroundStatus) -> BackgroundWork {
    BackgroundWork {
        item: BackgroundItem::Subagent {
            run: run.into(),
            session: session.map(SessionId::new),
        },
        title: run.into(),
        status,
        exit_code: None,
    }
}

fn listed(background: &SessionBackground) -> Vec<(String, WorkState, Option<u64>)> {
    background
        .rows(NOW, |_| LiveFacts::default())
        .into_iter()
        .map(|row| (row.id.id, row.state, row.ended_ago))
        .collect()
}

// Covers: `/background` must give each piece of work one row in the right
// state: running before ended, the newest end first, work that just ended
// not missing until the ended list is read again, and a run followed up
// under its old id not shown as ended.
// Owner: pure unit (background rows)
#[test]
fn each_piece_of_work_has_one_row() {
    use BackgroundStatus::{Cancelled, Completed, Failed, Lost, Running};
    let mut background = SessionBackground::default();
    background.update(vec![
        process("server", Running, None),
        process("just-ended", Completed, Some(3)),
        process("both", Completed, Some(0)),
        // As one a signal ended.
        process("crashed", Completed, None),
        subagent("again", Some("child"), Running),
    ]);
    background.ended = Some(vec![
        EndedBackgroundWork::new(process("lost", Lost, None), 1, None),
        EndedBackgroundWork::new(subagent("again", None, Completed), 1, Some(900)),
        EndedBackgroundWork::new(subagent("done", None, Completed), 1, Some(910)),
        EndedBackgroundWork::new(subagent("failed", None, Failed), 1, Some(920)),
        EndedBackgroundWork::new(process("stopped", Cancelled, None), 1, Some(940)),
        EndedBackgroundWork::new(process("both", Completed, Some(0)), 1, Some(990)),
    ]);
    let row = |id: &str, state, ago| (id.to_owned(), state, ago);
    assert_eq!(
        listed(&background),
        [
            row("server", WorkState::Running, None),
            row("again", WorkState::Running, None),
            row("just-ended", WorkState::Exited(Some(3)), None),
            row("crashed", WorkState::Exited(None), None),
            row("both", WorkState::Done, Some(10)),
            row("stopped", WorkState::Stopped, Some(60)),
            row("failed", WorkState::Failed, Some(80)),
            row("done", WorkState::Done, Some(90)),
            row("lost", WorkState::Lost, None),
        ]
    );
}

// Covers: a stop asked for shows until the work ended, also when a
// subagent's session opens in between, and not on a later run of its id.
// Owner: pure unit (background rows)
#[test]
fn a_stop_shows_until_its_work_ended() {
    use BackgroundStatus::{Cancelled, Running};
    let mut background = SessionBackground::default();
    background.update(vec![subagent("run", None, Running)]);
    background.stopping.insert(WorkId {
        kind: WorkKind::Agent,
        id: "run".into(),
    });
    let mut states = Vec::new();
    for status in [Running, Cancelled, Running] {
        background.update(vec![subagent("run", Some("child"), status)]);
        states.push(listed(&background)[0].1);
    }
    assert_eq!(
        states,
        [WorkState::Stopping, WorkState::Stopped, WorkState::Running]
    );
}
