use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

fn request(restarts: &mut Restarts, id: usize, ends: bool) -> bool {
    let params = json!({ "requestId": id.to_string() });
    restarts.event(&Event::new("Network.requestWillBeSent", params.clone()));
    if ends {
        restarts.event(&Event::new("Network.loadingFinished", params));
    }
    restarts.is_due()
}

// Covers: a page that polls for hours growing the browser without limit, also
// while it holds a stream open; and a restart cutting into a request when a
// quiet moment was to come.
// Owner: browser capture
#[test]
fn a_restart_waits_for_a_quiet_moment_but_not_forever() {
    let mut restarts = Restarts::default();
    // What was held open at one restart does not hold up the next.
    for (held_open, period) in [
        (None, RESTART_AFTER),
        (Some(1), RESTART_AT_LATEST),
        (None, RESTART_AFTER),
    ] {
        let due: Vec<usize> = (1..=period)
            .filter(|id| request(&mut restarts, *id, /*ends*/ held_open != Some(*id)))
            .collect();
        assert_eq!(due, [period]);
        restarts.restarted();
    }
}
