use pretty_assertions::assert_eq;
use rho_sdk::SessionId;

use super::{
    MessageValidationError, NoticePostError, SubagentNotice, SubagentNoticeBridge,
    ValidatedMessage, MAX_MESSAGE_BYTES, NOTICE_QUEUE_CAPACITY,
};

// Covers: empty and oversized bodies fail with named budgets
// Owner: app messaging policy
#[test]
fn validated_message_rejects_empty_and_oversized() {
    assert_eq!(
        ValidatedMessage::parse("   "),
        Err(MessageValidationError::Empty)
    );
    let too_big = "x".repeat(MAX_MESSAGE_BYTES + 1);
    assert_eq!(
        ValidatedMessage::parse(&too_big),
        Err(MessageValidationError::TooLarge {
            bytes: MAX_MESSAGE_BYTES + 1,
            max_bytes: MAX_MESSAGE_BYTES,
        })
    );
    assert_eq!(
        ValidatedMessage::parse("  hello  ").unwrap().into_string(),
        "hello"
    );
}

// Covers: unbound and full queue fail loud instead of dropping silently
// Owner: app notice bridge
#[test]
fn notice_bridge_fails_closed_when_unbound_or_full() {
    let bridge = SubagentNoticeBridge::new();
    let notice = sample_notice("a1");
    assert_eq!(bridge.post(notice.clone()), Err(NoticePostError::Unbound));

    let (mut receiver, permits) = bridge.bind_parent();
    for index in 0..NOTICE_QUEUE_CAPACITY {
        bridge
            .post(sample_notice(&format!("n{index}")))
            .expect("queue should accept up to capacity");
    }
    assert_eq!(
        bridge.post(sample_notice("overflow")),
        Err(NoticePostError::QueueFull {
            capacity: NOTICE_QUEUE_CAPACITY,
        })
    );
    assert_eq!(receiver.try_recv().unwrap().run_id, "n0");
    // Reading from the transport alone must not free budget: delivery/discards do.
    assert_eq!(permits.outstanding(), NOTICE_QUEUE_CAPACITY);
    permits.release(NOTICE_QUEUE_CAPACITY);
    bridge
        .post(sample_notice("after-release"))
        .expect("release frees a slot");
}

// Covers: a stale inbox release after rebind must not free the new generation's
// budget or panic. Old and new generations own independent counters.
// Owner: app notice bridge
#[test]
fn notice_permit_release_is_scoped_to_binding_generation() {
    let bridge = SubagentNoticeBridge::new();
    let (_old_receiver, old_permits) = bridge.bind_parent();
    bridge
        .post(sample_notice("old"))
        .expect("first generation accepts a notice");
    assert_eq!(old_permits.outstanding(), 1);

    let (_new_receiver, new_permits) = bridge.bind_parent();
    assert_eq!(new_permits.outstanding(), 0);
    bridge
        .post(sample_notice("new"))
        .expect("replacement generation starts with a fresh budget");
    assert_eq!(new_permits.outstanding(), 1);

    // Late discard from the abandoned binding only touches its own counter.
    old_permits.release(1);
    assert_eq!(old_permits.outstanding(), 0);
    assert_eq!(new_permits.outstanding(), 1);
    assert_eq!(
        bridge.post(sample_notice("still-counts")),
        Ok(()),
        "active generation still tracks its own accepted notice"
    );
    assert_eq!(new_permits.outstanding(), 2);
}

// Covers: rebind drains the retired receiver under the binding lock so a post
// that already returned Ok is retained with its matching permit generation
// instead of being dropped with the old receiver.
// Owner: app notice bridge
#[test]
fn notice_rebind_retains_in_flight_channel_notices_on_retired_generation() {
    let bridge = SubagentNoticeBridge::new();
    let (receiver, old_permits) = bridge.bind_parent();
    bridge
        .post(sample_notice("queued-a"))
        .expect("first notice accepted");
    bridge
        .post(sample_notice("queued-b"))
        .expect("second notice accepted");
    assert_eq!(old_permits.outstanding(), 2);

    let rebind = bridge.rebind_parent(Some(receiver));
    assert_eq!(
        rebind
            .retained
            .iter()
            .map(|notice| notice.run_id.as_str())
            .collect::<Vec<_>>(),
        vec!["queued-a", "queued-b"]
    );
    assert_eq!(old_permits.outstanding(), 2);
    assert_eq!(rebind.permits.outstanding(), 0);
    bridge
        .post(sample_notice("new-gen"))
        .expect("replacement generation accepts posts");
    assert_eq!(rebind.permits.outstanding(), 1);
    // Freeing retained notices only touches the retired generation.
    old_permits.release(2);
    assert_eq!(old_permits.outstanding(), 0);
    assert_eq!(rebind.permits.outstanding(), 1);
}

// Covers: reserve and enqueue stay under the binding lock so a concurrent
// rebind cannot open a gap where post acknowledges a notice that receiver
// replacement then discards. A channel and a barrier park the post inside the
// reservation-to-enqueue window; under the old unlock-before-enqueue ordering
// the binding lock probe succeeds and this test fails.
// Owner: app notice bridge
#[test]
fn notice_post_holds_binding_lock_from_reserve_through_enqueue() {
    use std::sync::{mpsc, Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    /// Tripwire for the post reaching its gap, which it does at once.
    const TEST_BUDGET: Duration = Duration::from_secs(10);

    let bridge = SubagentNoticeBridge::new();
    let (mut receiver, permits) = bridge.bind_parent();

    // Told once the post is in the gap; the barrier lets it go once the
    // probes below finish, so enqueue completes under the same binding lock
    // acquisition.
    let (in_gap, entered) = mpsc::channel();
    let leave_gap = Arc::new(Barrier::new(2));
    let post_bridge = bridge.clone();
    let post_leave_gap = Arc::clone(&leave_gap);

    let poster = thread::spawn(move || {
        post_bridge.post_with_enqueue_gap(sample_notice("locked"), &|| {
            in_gap.send(()).unwrap();
            post_leave_gap.wait();
        })
    });
    // A post that returns before its gap drops the sender, which fails this
    // at once.
    entered
        .recv_timeout(TEST_BUDGET)
        .expect("post should enter the reserve-to-enqueue gap within TEST_BUDGET (10 s)");

    // Under the old ordering the lock was released before enqueue, so a rebind
    // could install here while the retired receiver was still live.
    assert!(
        bridge.binding_lock_held(),
        "binding lock must stay held from reserve through enqueue"
    );

    // A smoke check: the rebind may run before or after the post leaves its
    // gap, and either way the acknowledged notice stays on the receiver it
    // targeted. The lock probe above is what catches the race.
    let rebind_bridge = bridge.clone();
    let rebind = thread::spawn(move || rebind_bridge.bind_parent());

    leave_gap.wait();
    let post_result = poster.join().expect("post thread");
    let (mut new_receiver, new_permits) = rebind.join().expect("rebind thread");
    assert_eq!(post_result, Ok(()));
    assert_eq!(receiver.try_recv().unwrap().run_id, "locked");
    assert_eq!(permits.outstanding(), 1);
    // Acknowledged notice stayed on the receiver it targeted; the replacement
    // binding is empty and does not inherit the old generation's budget.
    assert!(new_receiver.try_recv().is_err());
    assert_eq!(new_permits.outstanding(), 0);
}

// Covers: the steering slot is closed before publish, while the published
// child session runs no model turn, and after clear, so a parent message
// outside the live window cannot silently vanish.
// Owner: app messaging policy
#[tokio::test]
async fn steering_slot_is_closed_outside_the_live_window() {
    let slot = super::SteeringSlot::new();
    let message = super::ValidatedMessage::parse("course correction").unwrap();
    let unpublished = slot.send(&message).await.is_err();
    slot.publish(crate::app::session_runtime::SessionHandle::detached_for_tests());
    let idle = slot.send(&message).await.is_err();
    slot.clear();
    let cleared = slot.send(&message).await.is_err();
    assert_eq!((unpublished, idle, cleared), (true, true, true));
}

fn sample_notice(run_id: &str) -> SubagentNotice {
    SubagentNotice {
        acknowledged: Default::default(),
        run_id: run_id.into(),
        agent_id: "worker".into(),
        parent_session_id: SessionId::from_string("session-1").unwrap(),
        message: "blocked on schema".into(),
        delivery: super::NoticeDelivery::NextTurn,
    }
}
