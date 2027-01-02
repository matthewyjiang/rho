use std::path::PathBuf;

use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::methods::SessionNewParams;

fn node0() -> DaemonId {
    DaemonId::new("1b4e28ba-2fa1-11d2-883f-0016d3cca427").unwrap()
}

// Covers: a linked machine's `new` names it as the session's starter, with
// the label it started it through or none, in its wire form, and a query
// without one, as from a session or an earlier rho, reads as started by no
// machine.
// Owner: protocol wire contract.
#[test]
fn a_new_session_names_the_machine_that_started_it() {
    let params = SessionNewParams::new(PathBuf::from("/w"), Default::default());
    let cases = [
        (
            Some(MachineStarter::new(node0(), Some("grok".to_owned()))),
            Some(json!({"machine": node0(), "via": "grok"})),
        ),
        (
            Some(MachineStarter::new(node0(), None)),
            Some(json!({"machine": node0()})),
        ),
        (None, None),
    ];
    for (starter, wire) in cases {
        let mut query = params.clone();
        if let Some(starter) = starter {
            query = query.started_by_machine(starter);
        }
        let sent = serde_json::to_value(&query).unwrap();

        assert_eq!(sent.get("started_by_machine"), wire.as_ref());
        assert_eq!(
            serde_json::from_value::<SessionNewParams>(sent).unwrap(),
            query
        );
    }
}
