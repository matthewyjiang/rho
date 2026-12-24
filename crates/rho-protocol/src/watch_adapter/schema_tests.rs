use serde_json::Value;

const REGENERATE: &str = "regenerate it with `cargo run -p rho-protocol --example watch_adapter_schema > crates/rho-protocol/schema/watch-adapter.json`";

// Covers: the committed schema/watch-adapter.json, which adapter authors
// validate against, is what rho reads and writes.
// Owner: watch adapter schema.
#[test]
fn the_committed_schema_matches_the_types() {
    let committed = include_str!("../../schema/watch-adapter.json");
    let parsed: Value = serde_json::from_str(committed).expect("schema/watch-adapter.json is JSON");
    pretty_assertions::assert_eq!(
        parsed,
        super::document(),
        "schema/watch-adapter.json is stale; {REGENERATE}"
    );
    assert!(
        committed.replace("\r\n", "\n") == super::document_text(),
        "schema/watch-adapter.json is not laid out as the example prints it; {REGENERATE}"
    );
}
