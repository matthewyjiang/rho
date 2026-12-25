use std::sync::{Arc, Mutex};

use chrono::Utc;
use pretty_assertions::assert_eq;

use super::{LostBatch, LostEnd, LostInbox, LostKind, LostProcess};
use crate::tools::notification_format::MODEL_NOTIFICATION_BYTES;

fn lost(id: &str, command: &str, end: LostEnd) -> LostProcess {
    LostProcess {
        id: id.into(),
        command: command.into(),
        kind: LostKind::Task,
        held: false,
        end,
    }
}

// Covers: the notice groups the processes by what became of them, those the
// daemon ended apart from those that may still run and those that ended by
// themselves, which say how. Told that one it lost to a crash is gone, the
// agent would start a second beside the first.
// Owner: lost process notices.
#[test]
fn the_notice_tells_ended_processes_from_those_that_may_still_run() {
    let by_daemon = |second: u64| LostEnd::ByDaemon {
        at: Some(1_766_594_640 + second),
    };
    let batch = LostBatch(vec![
        lost("p1", "build", by_daemon(0)),
        lost("p2", "watch", LostEnd::OutOfSight),
        lost("p3", "serve", by_daemon(1)),
        lost("p4", "check", LostEnd::Exited(Some(3))),
    ]);
    let prompt = batch.prompt_in(&Utc);
    // Each entry is a paragraph of labelled lines; the words between are not.
    let mut groups: Vec<Vec<&str>> = vec![vec![]];
    for paragraph in prompt.split("\n\n") {
        if paragraph.starts_with("process_id: ") {
            groups.last_mut().unwrap().push(paragraph);
        } else {
            groups.push(vec![]);
        }
    }
    groups.retain(|group| !group.is_empty());
    assert_eq!(
        groups,
        [
            vec![
                "process_id: p1\ncommand: build\nkind: task",
                "process_id: p3\ncommand: serve\nkind: task",
            ],
            vec!["process_id: p2\ncommand: watch\nkind: task"],
            vec!["process_id: p4\ncommand: check\nkind: task\nresult: exited with code 3"],
        ],
        "{prompt}"
    );
}

// Covers: however long the commands and however many the processes, the
// notice stays in its budget, says of each command it cut that it did, and
// counts each process it left out, also of a paragraph with little room.
// Owner: lost process notices.
#[test]
fn a_long_notice_stays_in_its_budget_and_says_what_it_left_out() {
    // (processes the daemon ended, those out of sight, bytes of each
    // command), (whether each named command was cut, whether some are left
    // out)
    let cases = [
        ((1, 0, 2_000), (false, false)),
        ((1, 0, 50_000), (true, false)),
        ((20, 0, 50_000), (true, false)),
        ((500, 1, 50_000), (true, true)),
    ];
    for ((ended, out_of_sight, bytes), (cut, some_left_out)) in cases {
        let command = "x".repeat(bytes);
        let by_daemon = (0..ended).map(|_| LostEnd::ByDaemon { at: None });
        let ends = by_daemon.chain((0..out_of_sight).map(|_| LostEnd::OutOfSight));
        let batch = LostBatch(ends.map(|end| lost("p", &command, end)).collect());

        let prompt = batch.prompt_in(&Utc);

        let named = prompt.matches("process_id: ").count();
        let left_out: usize = prompt
            .lines()
            .filter_map(|line| {
                line.strip_prefix("... ")?
                    .split(' ')
                    .next()?
                    .parse::<usize>()
                    .ok()
            })
            .sum();
        assert_eq!(
            (
                prompt.len() <= MODEL_NOTIFICATION_BYTES,
                named + left_out,
                prompt.matches("[command cut: ").count(),
                left_out > 0,
            ),
            (
                true,
                ended + out_of_sight,
                if cut { named } else { 0 },
                some_left_out,
            ),
            "{ended} ended, {out_of_sight} out of sight, {bytes} bytes each"
        );
    }
}

// Covers: a lost task wakes only a session that may be woken; a lost
// service, and a task whose results a client held for the next turn, wake
// none; what a turn took and never read waits again, and what it read is
// told once the conversation is saved with it, and once.
// Owner: lost process inbox.
#[test]
fn a_lost_task_wakes_once_and_waits_until_a_turn_read_it() {
    let task = || lost("p1", "build", LostEnd::OutOfSight);
    let service = LostProcess {
        kind: LostKind::Service,
        ..task()
    };
    let held = LostProcess {
        held: true,
        ..task()
    };
    for (name, process, wakes) in [
        ("task", task(), true),
        ("service", service, false),
        ("held task", held, false),
    ] {
        let told = Arc::new(Mutex::new(Vec::new()));
        let inbox = LostInbox::new(vec![process.clone()], {
            let told = Arc::clone(&told);
            move |processes| told.lock().unwrap().extend_from_slice(processes)
        });
        let look = || {
            let told = told.lock().unwrap().len();
            (inbox.wakes(), inbox.has_any(), told)
        };

        let asleep = look();
        inbox.set_may_wake(true);
        let waiting = look();
        let mut unread = inbox.take();
        inbox.restore(&mut unread);
        let restored = look();
        inbox.commit(&mut inbox.take());
        let read = look();
        inbox.conversation_saved();
        inbox.conversation_saved();

        assert_eq!(
            [asleep, waiting, restored, read, look()],
            [
                (false, true, 0),
                (wakes, true, 0),
                (wakes, true, 0),
                (false, false, 0),
                (false, false, 1)
            ],
            "{name}"
        );
        assert_eq!(*told.lock().unwrap(), [process], "{name}");
    }
}
