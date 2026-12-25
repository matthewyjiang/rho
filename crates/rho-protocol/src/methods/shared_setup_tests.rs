use pretty_assertions::assert_eq;

use super::*;
use crate::SettingValue;

// Covers: a daemon of rho 3.34 or earlier, which reads `rho/shared/set` as
// `SharedSetParams`, takes an edit that also names the value it replaces.
// Owner: the protocol's compatibility within a major.
#[test]
fn a_daemon_that_does_not_know_what_an_edit_replaces_takes_it() {
    let machine = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let item = SettingKey::new("questionnaire.timeout_seconds");
    let value = |seconds| {
        vec![SettingChange::Set {
            key: item.clone(),
            value: SettingValue::Integer(seconds),
        }]
    };
    let edit = SharedSetParams::Edit {
        writer: SharedWriter::new(machine, "generation".to_owned()),
        item: item.clone(),
        value: value(9),
        seen: Vec::new(),
        local: None,
    };
    let replaces = SharedLocal::new(value(5), /*revision*/ None);
    let query = SharedSetQuery::new(edit.clone(), Some(replaces));
    let sent = serde_json::to_string(&query).unwrap();
    assert_eq!(
        serde_json::from_str::<SharedSetQuery>(&sent).unwrap(),
        query
    );
    assert_eq!(
        serde_json::from_str::<SharedSetParams>(&sent).unwrap(),
        edit
    );
}
