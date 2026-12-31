use std::{cell::RefCell, pin::pin};

use futures_util::poll;
use pretty_assertions::assert_eq;
use tokio::sync::{mpsc, oneshot};

use super::{Read, Reads};
use crate::tui::daemon_requests::{Change, Control};

// Covers: reads go at once, beside those unanswered; a change waits for
// every read sent before it, and a read sent after it waits for it.
// Owner: TUI control worker
#[tokio::test]
async fn a_change_waits_for_the_reads_before_it_and_holds_those_after() {
    let (sender, mut requests) = mpsc::unbounded_channel();
    for control in [
        Control::Read(Read::Jobs),
        Control::Read(Read::Mcp),
        Control::Change(Change::Rename("renamed".into())),
        Control::Read(Read::Processes(None)),
    ] {
        sender.send(control).unwrap();
    }
    let started = RefCell::new(Vec::new());
    let answers = RefCell::new(Vec::new());
    let start = |read| {
        started.borrow_mut().push(read);
        let (answer, answered) = oneshot::channel::<()>();
        answers.borrow_mut().push(answer);
        async move {
            let _ = answered.await;
        }
    };
    let mut reads = Reads::new();

    {
        let mut change = pin!(reads.next_change(&mut requests, start));
        assert!(poll!(change.as_mut()).is_pending());
        assert_eq!(*started.borrow(), [Read::Jobs, Read::Mcp]);
        answers.borrow_mut().remove(0).send(()).unwrap();
        assert!(poll!(change.as_mut()).is_pending());
        answers.borrow_mut().remove(0).send(()).unwrap();
        let Some(Change::Rename(title)) = change.await else {
            panic!("the rename comes next");
        };
        assert_eq!(title, "renamed");
        assert_eq!(*started.borrow(), [Read::Jobs, Read::Mcp]);
    }

    drop(sender);
    assert!(reads.next_change(&mut requests, start).await.is_none());
    assert_eq!(
        *started.borrow(),
        [Read::Jobs, Read::Mcp, Read::Processes(None)]
    );
}
