use std::collections::BTreeMap;

use pretty_assertions::assert_eq;

use super::*;
use crate::workflow::{
    test_support::{agent_node, id, workflow},
    ResolvedNode, WorkflowLayout, WorkflowStore, WorkspaceAccess,
};

// Covers: JSON formatting or map order could change plan identity and break exact resume.
// Owner: workflow canonical encoding.
#[test]
fn representative_program_has_stable_binary_digest() {
    let workflow = workflow(vec![agent_node("inspect", &[], WorkspaceAccess::ReadOnly)]);
    assert_eq!(
        program_digest(&workflow).unwrap().0,
        "sha256:33e69101a6cbabb61086fad6bad236b9dd703d2b41910f80767c55cdd0a8bdac"
    );
    assert!(canonical_bytes(&workflow).unwrap().starts_with(DOMAIN));
}

// Covers: a change to how a plan holds its agents' runtime options could
// change the saved bytes or the hash, so plans saved before it would no
// longer load or resume. In the plan, one agent has options and the other
// has none, which saves no `options` key.
// Owner: workflow canonical encoding.
//
// The fixture is the `graph.json` that `WorkflowStore::create_plan` saved on
// main at 2709ead5f2b1c1791660b9cb24c987569b233641, whose plans held
// `RuntimeOptions`, for `test_support`'s workflow with the options below, named
// in that order. Never regenerate it from newer code: a difference means old
// plans break.
#[test]
fn plan_with_runtime_options_keeps_the_bytes_and_hash_main_saved() {
    let frozen_by_main =
        include_str!("fixtures/plan_with_runtime_options.json").replace("\r\n", "\n");
    let graph: FrozenWorkflow = serde_json::from_str(&frozen_by_main).unwrap();
    let ResolvedNode::Agent(cloud) = &graph.resolved_nodes[&id("cloud")] else {
        panic!("cloud is an agent");
    };
    assert_eq!(
        cloud.options,
        BTreeMap::from(
            [("repos", "rho"), ("platform", "macos"), ("agent", "fast")]
                .map(|(id, value)| (id.to_owned(), value.to_owned()))
        )
    );
    assert_eq!(
        program_digest(&graph).unwrap().0,
        "sha256:991e70c5a2f5df92d4aa887e126082c99772420f831df0e3c305bcae9adb496e"
    );

    let home = tempfile::tempdir().unwrap();
    let store = WorkflowStore::new(home.path()).unwrap();
    // Saving and loading each check the plan's own hash against its contents.
    let plan_id = store
        .create_plan(
            &graph,
            "workspace-id".to_owned(),
            &BTreeMap::from([("//workflow.star".to_owned(), "WORKFLOW = None".to_owned())]),
        )
        .unwrap()
        .manifest
        .plan_id;
    let saved =
        std::fs::read_to_string(WorkflowLayout::new(home.path()).plan_graph(plan_id)).unwrap();
    assert_eq!(saved, frozen_by_main);
    assert_eq!(store.load_plan(plan_id).unwrap().graph, graph);
}
