use std::path::Path;

use pretty_assertions::assert_eq;

use super::*;

// Covers: what a session runs without reaches every session above it, up to
// the person's, but no session beside it, and a reload changes no list above
// it but to add. One it started is as watched as it is.
// Owner: hook watch
#[test]
fn a_started_sessions_missing_hooks_reach_the_first_session() {
    let problem = |name: &str| HookConfigError::at_file(Path::new(name), "wrong");
    let person = Watch::new(Presence::PersonThere);
    let lead = person.of_started();
    let worker = lead.of_started();
    let beside = person.of_started();

    worker.tell(&[problem("a")]);
    worker.tell(&[problem("a")]);
    lead.replace(&[problem("b")]);

    assert_eq!(
        [&person, &lead, &worker, &beside].map(Watch::missing),
        [
            vec![problem("a"), problem("b")],
            vec![problem("b"), problem("a")],
            vec![problem("a")],
            vec![],
        ]
    );
    assert_eq!(worker.presence(), Presence::PersonThere);
}

// Covers: a reload clears what the session itself missed, and what a subagent
// that ended did, but not what one that still runs does, which isn't its own.
// Owner: hook watch
#[test]
fn a_reload_keeps_what_a_running_subagent_misses() {
    let problem = |name: &str| HookConfigError::at_file(Path::new(name), "wrong");
    let person = Watch::new(Presence::PersonThere);
    person.tell(&[problem("own")]);
    let ended = person.of_started();
    ended.tell(&[problem("ended")]);
    drop(ended);
    let running = person.of_started();
    running.tell(&[problem("running")]);

    person.replace(&[]);

    assert_eq!(person.missing(), vec![problem("running")]);
    assert_eq!(person.own_missing(), vec![]);
}
