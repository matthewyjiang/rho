use pretty_assertions::assert_eq;
use rho_protocol::{QueueRemoval, SteerId};
use tempfile::TempDir;

use super::{
    super::{next::tests::answered, tests::message, Asker, Message, Owner, Place},
    *,
};
use crate::{
    app::{
        daemon_host::sessions::test_sessions::{insert, opened, Load, TEST_BUDGET},
        session_runtime::HangUntilCancel,
    },
    cli_runtime::parent_messages::message_channel,
};

/// Puts a message for the turn under way in `session`'s queue, offered to it
/// and not taken yet.
fn offered(session: &LoadedSession) -> Arc<Message> {
    let waits = Arc::new(Message {
        steers: true,
        ..(*message("waits", Owner::Person)).clone()
    });
    session.queue.add(&waits, Place::Last).unwrap();
    session.queue.joins(&waits.turn, Some(Joining::Offered));
    waits
}

// Covers: a message removed once its run ended and before the turn's next
// one takes steers, as after a plan was approved, is given back as that end
// is told.
// Kills: a removal that waits for the whole turn, and holds up every other.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_is_given_back_between_two_runs_of_its_turn() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, session) = answered(&root, &home).await;
    let waits = offered(&session);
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

// Covers: the model takes a message before the daemon heard which of the
// queue's it is: clients are told by the turn the queue lists it as.
// Kills: a client that never learns that the message can't be taken back.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_the_model_took_at_once_is_told_by_its_turn() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (_sessions, session) = answered(&root, &home).await;
    let waits = offered(&session);
    let steer = SteerId::new("steer");
    let mut took = SessionEvent::SteeringDelivered { id: steer.clone() };

    session.name_queued([&mut took]);
    session.queue_staged(&waits.turn, &steer);

    let told: Vec<_> = session
        .feed
        .buffered_for_tests()
        .into_iter()
        .filter_map(|event| match event {
            SessionEvent::SteeringDelivered { id } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(told, [SteerId::new(waits.turn.as_str())]);
}

// Covers: a run starts while a message is still being offered to the turn,
// too early for that run, which refuses it: the turn is offered it again.
// Kills: a message that waits for the turn's end with nothing to offer it.
// Owner: daemon session queue.
#[tokio::test]
async fn a_message_offered_as_a_run_starts_is_offered_again() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let (sessions, _) = answered(&root, &home).await;
    let provider = Arc::new(HangUntilCancel);
    let session = opened(
        &sessions,
        &root,
        Load::Saved,
        provider,
        /*parent*/ None,
    )
    .await;
    let session = insert(
        &sessions,
        LoadedSession {
            // Its turns take messages with no model to run.
            runtime: AgentRuntime::Kiro,
            ..session
        },
    );
    session.turn().active = Some(TurnId::new("under way"));
    let (messages, mut inbox) = message_channel();
    session.acp_steers.open(messages);
    let waits = offered(&session);

    let offering = session.queue.joining.lock().await;
    session.join_turn();
    session.queue.joins(&waits.turn, None);
    drop(offering);

    let taken = tokio::time::timeout(TEST_BUDGET, inbox.recv()).await;
    assert!(taken.expect("it is offered again").is_some());
}
