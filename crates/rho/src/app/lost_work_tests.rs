use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;

use super::{LostInbox, LostWork};
use crate::app::{
    lost_processes::{LostEnd, LostKind, LostProcess},
    lost_subagents::{LostSubagent, SubagentEnd},
};
use crate::subagent::RunStatus;

/// A lost task.
fn task() -> LostProcess {
    LostProcess {
        id: "p1".into(),
        command: "build".into(),
        kind: LostKind::Task,
        held: false,
        end: LostEnd::OutOfSight,
    }
}

fn subagent(held: bool) -> LostWork {
    LostWork::Subagent(Box::new(LostSubagent {
        run: "a1b2c3".into(),
        task: "review".into(),
        session: None,
        held,
        end: SubagentEnd::ByDaemon,
        status: RunStatus::default(),
    }))
}

// Covers: a lost task or subagent wakes only a session that may be woken; a
// lost service, and work whose results a client held for the next turn, wake
// none; what a turn took and never read waits again, and what it read is
// told once the conversation is saved with it, and once.
// Owner: lost work inbox.
#[test]
fn a_lost_task_wakes_once_and_waits_until_a_turn_read_it() {
    let service = LostWork::Process(LostProcess {
        kind: LostKind::Service,
        ..task()
    });
    let held = LostWork::Process(LostProcess {
        held: true,
        ..task()
    });
    for (name, work, wakes) in [
        ("task", LostWork::Process(task()), true),
        ("subagent", subagent(/*held*/ false), true),
        ("held subagent", subagent(/*held*/ true), false),
        ("service", service, false),
        ("held task", held, false),
    ] {
        let told = Arc::new(Mutex::new(Vec::new()));
        let inbox = LostInbox::new(vec![work.clone()], {
            let told = Arc::clone(&told);
            move |work| told.lock().unwrap().extend_from_slice(work)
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
        assert_eq!(*told.lock().unwrap(), [work], "{name}");
    }
}
