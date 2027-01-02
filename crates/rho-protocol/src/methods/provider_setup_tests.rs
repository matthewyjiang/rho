use super::*;
use crate::ProviderEntry;
use serde_json::{from_value, json};

#[test]
fn unknown_form_controls_remain_readable() {
    let entry: ProviderEntry = from_value(json!({
        "id":"local", "name":"Local",
        "setup":{"purpose":"conversation", "methods":[
            {"id":"new", "revision":"1", "label":"New", "kind":"form",
            "fields":[{"id":"gate", "label":"Gate", "required":true, "input":{"kind":"pinpad","digits":6}}]},
            {"id":"other", "revision":"1", "label":"Other", "kind":"login", "fields":[]}
        ]}
    }))
    .unwrap();
    let methods = entry.setup.methods;
    assert_eq!(methods[0].fields[0].input, SetupInput::Unknown);
    assert_eq!(methods[1].kind, SetupKind::Login);
}

// Covers: a saved key must not go to another server, nor to the same one in
// clear text. Owner: the rule both the daemon and a form apply.
#[test]
fn a_saved_key_stays_with_its_server() {
    let saved = "https://example.com:8443/v1";
    for (address, server, exact) in [
        ("https://example.com:8443/v1/", true, true),
        ("https://example.com:8443/v2", true, false),
        ("http://example.com:8443/v1", false, false),
        ("https://example.com/v1", false, false),
        ("https://example.org:8443/v1", false, false),
        ("https:", true, true),
    ] {
        assert_eq!(
            (
                SetupKeyScope::Server.keeps(saved, address),
                SetupKeyScope::Address.keeps(saved, address),
            ),
            (server, exact),
            "{address}"
        );
    }
}
