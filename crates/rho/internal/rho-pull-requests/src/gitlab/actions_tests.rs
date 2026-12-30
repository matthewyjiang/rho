use super::*;

#[test]
fn draft_requires_confirmation_even_on_graphql_partial_success() {
    let mut response = json!({"data": {"mergeRequestSetDraft": {
        "errors": [], "mergeRequest": {"iid": "7", "draft": false}
    }}});
    let ready = |value: &Value| confirm_draft(value, "7", /*draft*/ false);
    ready(&response).unwrap();
    assert!(confirm_draft(&response, "7", /*draft*/ true).is_err());
    response["errors"] = json!([{"message": "denied"}]);
    assert!(ready(&response).is_err());
    response["errors"] = json!([]);
    response["data"]["mergeRequestSetDraft"]["errors"] = json!(["denied"]);
    assert!(ready(&response).is_err());
}

#[test]
fn plain_merge_must_keep_the_branch_and_commit_history() {
    let project = json!({"merge_method":"merge", "squash_option":"default_off", "remove_source_branch_after_merge":false});
    let mr = json!({
        "should_remove_source_branch": null, "force_remove_source_branch": false,
        "squash": false, "squash_on_merge": false, "merge_when_pipeline_succeeds": false
    });
    let allowed = |mr: &Value, project: &Value| {
        let policy: MergePolicy = serde_json::from_value(mr.clone()).unwrap();
        policy.allows_merge(&serde_json::from_value(project.clone()).unwrap())
    };
    assert!(allowed(&mr, &project));
    for (key, value) in [
        ("merge_method", json!("ff")),
        ("merge_method", json!("rebase_merge")),
        ("squash_option", json!("always")),
        ("squash_option", json!("unknown")),
        ("remove_source_branch_after_merge", json!(true)),
    ] {
        let mut changed = project.clone();
        changed[key] = value;
        assert!(!allowed(&mr, &changed), "{changed}");
    }
    for key in mr.as_object().unwrap().keys() {
        let mut changed = mr.clone();
        changed[key] = json!(true);
        assert!(!allowed(&changed, &project), "{key}");
        changed.as_object_mut().unwrap().remove(key);
        assert!(!allowed(&changed, &project), "missing {key}");
    }
}
