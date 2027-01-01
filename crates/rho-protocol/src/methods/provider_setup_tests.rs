use super::*;
use crate::{ProviderEntry, ProviderListParams};
use serde_json::{from_value, json, to_value};

#[test]
fn old_list_and_unknown_form_controls_remain_readable() {
    assert_eq!(to_value(ProviderListParams::new()).unwrap(), json!({}));
    let legacy = json!({"id":"local", "name":"Local", "methods":[]});
    let entry: ProviderEntry = from_value(legacy.clone()).unwrap();
    assert_eq!(to_value(entry).unwrap(), legacy);
    let mut future = legacy;
    future["setup"] = json!({"purpose":"conversation", "methods":[
        {"target":{"id":"new", "saved":{}, "key":"none"}, "label":"New", "kind":"form",
        "fields":[{"id":"gate", "label":"Gate", "required":true, "input":{"kind":"pinpad","digits":6}}]},
        {"target":{"id":"other", "saved":{}, "key":"none"}, "label":"Other", "kind":"login", "fields":[]}
    ]});
    let entry: ProviderEntry = from_value(future).unwrap();
    let methods = entry.setup.unwrap().methods;
    assert_eq!(methods[0].fields[0].input, SetupInput::Unknown);
    assert_eq!(methods[1].kind, SetupKind::Login);
}
