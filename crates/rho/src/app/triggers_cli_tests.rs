use pretty_assertions::assert_eq;
use rho_protocol::{
    JobState, ListedTrigger, PermissionMode, SessionId, Trigger, TriggerFailure, TriggerHold,
    TriggerItems, TriggerList, TriggerRun, TriggerTarget, TriggerTime,
};

use super::text;

// Covers: a trigger that waits for a person, or whose check broke, read as
// one that works, a failed run forgotten or shown twice, an agent's as a
// person's, or one as held to another limit than its own, or as opening its
// sessions as usual when it names their agent or mode; what its items have; or why it waits not said
// Owner: `rho triggers`
#[test]
fn the_list_shows_where_each_trigger_stands() {
    // 2027-01-15 08:00 UTC.
    let now = 1_800_000_000;
    let hour = 60 * 60;
    let session = SessionId::new("0123456789abcdef");
    let target = TriggerTarget::Session {
        session: session.clone(),
    };
    let mut ci = Trigger::new("ci-main", "Fix it.", target.clone());
    ci.when = Some(TriggerTime::Every { seconds: hour });
    let run = |state| TriggerRun::new(now - hour, Some(now - 3 * hour), session.clone(), state);
    let mut held = run(JobState::WaitingForInput);
    held.mode_limit = Some(PermissionMode::Supervised);
    let mut paused = Trigger::new("old", "Look.", target);
    paused.paused = true;
    let failed = TriggerHold::CheckFailed {
        message: "exit status: 1\nno network".into(),
    };
    let mut busy = ci.clone();
    busy.name = "busy".into();
    busy.daily_limit = Some(200);
    let limit = TriggerHold::Limit { until: now + hour };
    let folder = TriggerTarget::Workspace {
        path: "/work".into(),
    };
    let mut reviews = Trigger::new("reviews", "Look.", folder);
    reviews.agent = Some("reviewer".into());
    reviews.permission_mode = Some(PermissionMode::Plan);
    let folder = TriggerTarget::Workspace {
        path: "/work".into(),
    };
    let mut tickets = Trigger::new("tickets", "Look.", folder);
    tickets.per_item = true;
    let list = TriggerList::new(vec![
        ListedTrigger::new(busy, Some(now + hour), None, Some(limit)),
        ListedTrigger::new(
            ci.clone(),
            Some(now + hour),
            Some(run(JobState::WaitingForInput)),
            None,
        )
        .last_failure(Some(TriggerFailure::new(now - 2 * hour, session.clone()))),
        ListedTrigger::new(ci.clone(), None, Some(held), None),
        // Cut off by a stop of Rho: its own time says when.
        ListedTrigger::new(ci.clone(), None, Some(run(JobState::Interrupted)), None)
            .last_failure(Some(TriggerFailure::new(now - hour, session.clone()))),
        // Failed, and a person goes on in its session.
        ListedTrigger::new(ci.clone(), None, Some(run(JobState::Running)), None)
            .last_failure(Some(TriggerFailure::new(now - hour, session.clone()))),
        ListedTrigger::new(ci, Some(now + hour), None, Some(failed)),
        ListedTrigger::new(paused, None, None, None)
            .added_by(Some(SessionId::new("3f2a91c0deadbeef"))),
        ListedTrigger::new(reviews, None, None, None),
        ListedTrigger::new(tickets.clone(), None, None, None).per_item(TriggerItems::new(
            30,
            ["4211", "4207", "4199"].map(str::to_owned).into(),
            2,
            12,
        )),
        ListedTrigger::new(tickets, None, None, None).per_item(TriggerItems::new(
            1,
            vec!["The".to_owned()],
            0,
            0,
        )),
    ]);
    let expected = "\
busy     Every hour  Limit reached
  next 09:00 · up to 200 a day · session 01234567
  it reached its limit of 200 runs in 24 hours; it may run again from 09:00
ci-main  Every hour  Needs you
  next 09:00 · last 07:00 · due 05:00 · failed 06:00 · session 01234567
ci-main  Every hour  Needs you
  last 07:00 · due 05:00 · session 01234567
  Supervised, as its session was
ci-main  Every hour  Turn failed
  last 07:00 · due 05:00 · session 01234567
ci-main  Every hour  Running
  last 07:00 · due 05:00 · failed 07:00 · session 01234567
ci-main  Every hour  Check failed
  next 09:00 · session 01234567
  exit status: 1
  no network
old      By hand     Paused
  session 01234567 · added by session 3f2a91c0
reviews  By hand     Ready
  agent reviewer · in Plan · new sessions in /work
tickets  By hand     Ready
  30 items: 4211, 4207, 4199, … · 2 need you · 12 lines waiting · a session for each item in /work
tickets  By hand     Ready
  1 item: The · a session for each item in /work
";
    assert_eq!(text(&list, now, &chrono::Utc), expected);
}
