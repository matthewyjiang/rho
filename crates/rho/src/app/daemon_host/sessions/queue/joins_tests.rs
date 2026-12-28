use pretty_assertions::assert_eq;
use rho_protocol::{QueueRemoval, SteerId};
use tempfile::TempDir;

use super::{
    super::{next::tests::answered, tests::message, Asker, Message, Owner, Place},
    *,
};

// Covers: a message removed once its run ended and before the turn's next
// one takes steers, as after a plan was approved, is given back as that end
// is told.
// Kills: a removal that waits for the whole turn, and holds up every other.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_is_given_back_between_two_runs_of_its_turn() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let waits = Arc::new(Message {
        steers: true,
        ..(*message("waits", Owner::Person)).clone()
    });
    session.queue.add(&waits, Place::Last).unwrap();
    session.queue.joins(&waits.turn, Some(Joining::Offered));
    session.queue_staged(&waits.turn, &SteerId::new("steer"));

    let id = session_to_wire(session.id.clone());
    // In this order: the removal asks a run that has ended, and waits.
    let (removed, ()) = tokio::join!(
        biased;
        sessions.remove_queued(&id, &waits.turn, &Asker::Person),
        async { session.turn_reads_no_more(ReadUpTo::ItsRun) },
    );

    assert_eq!(removed.unwrap().outcome, QueueRemoval::Removed);
}
