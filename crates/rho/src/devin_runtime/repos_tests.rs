use agent_client_protocol::v1::schema::{Meta, SessionConfigOption, SessionConfigSelectOption};
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::{next_page, pick};

fn select(id: &str, current: &str, values: &[(&str, &str)]) -> SessionConfigOption {
    SessionConfigOption::select(
        id.to_owned(),
        id.to_owned(),
        current.to_owned(),
        values
            .iter()
            .map(|(value, name)| {
                SessionConfigSelectOption::new(value.to_string(), name.to_string())
            })
            .collect::<Vec<_>>(),
    )
}

fn meta(value: Value) -> Meta {
    serde_json::from_value(value).unwrap()
}

// Covers: which of Devin's `repos` values names the workspace's
// repository (`host/owner/name`): its `owner/name`, or it whole, in any
// case, a `.git` ignored, but never another repository; and the refusal
// for one the org doesn't list, naming the org and at most 20 of the
// repositories it lists; no repository when Devin offers no `repos`.
// Owner: Devin runtime (repos).
#[test]
fn the_workspace_repository_is_found_among_devins_values_or_refused() {
    let org = select("org_id", "org-1", &[("org-1", "Personal")]);
    let offered = |values: &[&str]| {
        let values: Vec<_> = values.iter().map(|value| (*value, "")).collect();
        vec![org.clone(), select("repos", "", &values)]
    };
    let found = |value: &str| Ok(Some(value.to_owned().into()));
    let many: Vec<String> = (0..22).map(|n| format!("a/r{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();

    assert_eq!(
        [
            pick("github.com/owner/name", &offered(&["x/y", "owner/name"])),
            pick("github.com/Owner/Name.git", &offered(&["owner/name"])),
            pick("github.com/owner/name", &offered(&["Owner/Name"])),
            pick("gitlab.com/group/sub/name", &offered(&["group/sub/name"])),
            pick("github.com/owner/name", &offered(&["github.com/owner/name"])),
            pick("github.com/owner/name", &offered(&["owner/name-ui", "x/y"])),
            pick("github.com/owner/name", &offered(&[])),
            pick("github.com/owner/name", &offered(&many)),
            pick("github.com/owner/name", std::slice::from_ref(&org)),
        ],
        [
            found("owner/name"),
            found("owner/name"),
            found("Owner/Name"),
            found("group/sub/name"),
            found("github.com/owner/name"),
            Err("devin can't reach github.com/owner/name: organization \"Personal\" doesn't list it (it lists: owner/name-ui, x/y); connect it in Devin, or set the repos option to \"\" to run without one".to_owned()),
            Err("devin can't reach github.com/owner/name: organization \"Personal\" doesn't list it (it lists none); connect it in Devin, or set the repos option to \"\" to run without one".to_owned()),
            Err(format!(
                "devin can't reach github.com/owner/name: organization \"Personal\" doesn't list it (it lists: {}, and 2 more); connect it in Devin, or set the repos option to \"\" to run without one",
                many[..20].join(", ")
            )),
            Ok(None),
        ]
    );
}

// Covers: a page of `repos` asks for the next only while Devin marks one,
// with exactly the cursor it gave.
// Owner: Devin runtime (repos).
#[test]
fn a_page_asks_for_the_next_while_devin_marks_one() {
    let page = |value: Value| select("repos", "", &[]).meta(meta(value));

    assert_eq!(
        [
            next_page(&page(
                json!({"cognition.ai/hasNext": true, "cognition.ai/after": "c2", "cognition.ai/before": "c0"})
            )),
            next_page(&page(
                json!({"cognition.ai/hasNext": false, "cognition.ai/after": "c3"})
            )),
            next_page(&page(json!({"cognition.ai/hasNext": true}))),
            next_page(&select("repos", "", &[])),
        ],
        [
            Some(meta(json!({"cognition.ai/after": "c2"}))),
            None,
            None,
            None
        ]
    );
}
