use std::sync::{mpsc::channel, Arc, Mutex};

use pretty_assertions::assert_eq;

use super::{Refresh, Wanted};

// Covers: lists that arrive during a pass, as several clients' do, must cause
// one more pass and not one each, for all they asked and no more, so that a
// list of one workspace does not read every other; a pass that panics must not
// end refreshing.
// Owner: session index refresh
#[test]
fn requests_during_a_pass_cause_one_more_for_what_they_asked() {
    let workspaces =
        |keys: &[&str]| Wanted::Workspaces(keys.iter().map(|key| (*key).to_owned()).collect());
    let one = |key: &str| Wanted::workspace(key.to_owned());
    for (asked, then) in [
        ([one("b"), one("c"), one("b")], workspaces(&["b", "c"])),
        ([one("b"), Wanted::All, one("c")], Wanted::All),
    ] {
        let refresh = Arc::new(Refresh::default());
        let (began, passes) = channel();
        let (finish, finished) = channel::<()>();
        let finished = Mutex::new(finished);
        // The refresh thread drops `began` when it ends, which ends `passes`.
        refresh.request(one("a"), move |wanted| {
            began.send(wanted).unwrap();
            // Returns once the test has asked three times.
            let _ = finished.lock().unwrap().recv();
            panic!("a pass that fails");
        });
        assert_eq!(passes.recv().unwrap(), one("a"));
        for wanted in asked {
            refresh.request(wanted, |_| unreachable!("the running pass goes again"));
        }
        drop(finish);
        assert_eq!(passes.iter().collect::<Vec<_>>(), [then]);

        let (ran, later) = channel();
        refresh.request(one("d"), move |wanted| ran.send(wanted).unwrap());
        assert_eq!(later.iter().collect::<Vec<_>>(), [one("d")]);
    }
}
