use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

// Covers: a new client can read a daemon without display metadata, and
// older clients still get the command and cursor from an enriched answer.
// Owner: protocol wire contract.
#[test]
fn process_metadata_is_optional_and_flat_in_both_views() {
    let process =
        json!({"id": "p", "command": "cargo build", "state": "running", "elapsed_seconds": 1});
    let legacy = json!({
        "processes": [process],
        "output": {"process": process, "first_cursor": 0, "next_cursor": 1, "chunks": []},
    });
    let original: SessionProcessesResponse = serde_json::from_value(legacy.clone()).unwrap();
    let mut answer: SessionProcessesAnswer = serde_json::from_value(legacy).unwrap();
    assert_eq!(answer, SessionProcessesAnswer::from(original.clone()));
    let row = &mut answer.processes[0];
    row.title = Some("Build Rho UI".into());
    row.preview = Some("Compiling".into());
    answer.output.as_mut().unwrap().process = row.clone();
    let wire = serde_json::to_value(answer).unwrap();
    assert_eq!(wire["output"]["process"]["preview"], "Compiling");
    assert_eq!(wire["processes"][0]["title"], "Build Rho UI");
    assert_eq!(
        serde_json::from_value::<SessionProcessesResponse>(wire).unwrap(),
        original
    );
}
