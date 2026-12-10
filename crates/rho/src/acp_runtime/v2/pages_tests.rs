use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigSelectGroup, SessionConfigSelectOption,
};
use pretty_assertions::assert_eq;

use super::merged;

fn value(value: &str) -> SessionConfigSelectOption {
    SessionConfigSelectOption::new(value.to_owned(), value.to_owned())
}

fn ungrouped(values: &[&str], cursor: &str) -> SessionConfigOption {
    SessionConfigOption::select(
        "repos".to_owned(),
        "repos".to_owned(),
        String::new(),
        values.iter().map(|v| value(v)).collect::<Vec<_>>(),
    )
    .meta(
        serde_json::from_value::<agent_client_protocol::v1::schema::Meta>(
            serde_json::json!({ "cursor": cursor }),
        )
        .unwrap(),
    )
}

fn grouped(groups: &[(&str, &[&str])], cursor: &str) -> SessionConfigOption {
    SessionConfigOption::select(
        "repos".to_owned(),
        "repos".to_owned(),
        String::new(),
        groups
            .iter()
            .map(|(id, values)| {
                SessionConfigSelectGroup::new(
                    id.to_string(),
                    id.to_string(),
                    values.iter().map(|v| value(v)).collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>(),
    )
    .meta(
        serde_json::from_value::<agent_client_protocol::v1::schema::Meta>(
            serde_json::json!({ "cursor": cursor }),
        )
        .unwrap(),
    )
}

// Covers: a later page's values join the option's after its own, once
// each, grouped or not, and the option then says where the pages read so
// far end (the page's `_meta`); a page of another shape merges nothing.
// Owner: ACP v2 setup (paged select options).
#[test]
fn a_later_page_adds_its_new_values_and_its_cursor() {
    assert_eq!(
        [
            merged(&ungrouped(&["a", "b"], "1"), &ungrouped(&["b", "c"], "2")),
            merged(
                &grouped(&[("x", &["a"])], "1"),
                &grouped(&[("x", &["a", "b"]), ("y", &["c"])], "2")
            ),
            merged(&ungrouped(&["a"], "1"), &grouped(&[("x", &["b"])], "2")),
        ],
        [
            Some(ungrouped(&["a", "b", "c"], "2")),
            Some(grouped(&[("x", &["a"]), ("x", &["b"]), ("y", &["c"])], "2")),
            None,
        ]
    );
}
