use pretty_assertions::assert_eq;
use rho_protocol::{
    JobState, ListedTrigger, SessionId, Trigger, TriggerHold, TriggerList, TriggerRun,
    TriggerTarget, TriggerTime,
};

use super::text;

// Covers: a trigger that waits for a person, or whose check broke, read as
// one that works, or an agent's as a person's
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
    let mut paused = Trigger::new("old", "Look.", target);
    paused.paused = true;
    let failed = TriggerHold::CheckFailed {
        message: "exit status: 1\nno network".into(),
    };
    let list = TriggerList::new(vec![
        ListedTrigger::new(
            ci.clone(),
            Some(now + hour),
            Some(run(JobState::WaitingForInput)),
            None,
        ),
        ListedTrigger::new(ci, Some(now + hour), None, Some(failed)),
        ListedTrigger::new(paused, None, None, None)
            .added_by(Some(SessionId::new("3f2a91c0deadbeef"))),
    ]);
    let expected = "\
ci-main  Every hour  Needs you
  next 09:00 · last 07:00 · due 05:00 · session 01234567
ci-main  Every hour  Check failed
  next 09:00 · session 01234567
  exit status: 1
  no network
old      By hand     Paused
  session 01234567 · added by session 3f2a91c0
";
    assert_eq!(text(&list, now, &chrono::Utc), expected);
}
