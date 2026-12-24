use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

/// Nodes from `(id, group, after)`, with no group for `""`.
fn nodes(of: &[(&str, &str, &[&str])]) -> Vec<Node> {
    of.iter()
        .map(|(id, group, after)| {
            let group = (!group.is_empty()).then_some(group);
            let node = json!({
                "id": id, "name": id, "state": "passed", "group": group, "after": after,
            });
            serde_json::from_value(node).expect("a node")
        })
        .collect()
}

// Covers: an order that no client can draw is refused with the stages that
// make it, also through a group, and one that only looks like a loop isn't.
// Owner: watch adapter flow order.
#[test]
fn an_order_is_whole_and_has_no_loop() {
    type Case<'a> = (
        &'a [(&'a str, &'a str, &'a [&'a str])],
        Result<(), Disorder<'a>>,
    );
    let cases: [Case; 8] = [
        // Side by side, two ways to one stage, and a link another one implies.
        (
            &[
                ("d", "", &["b", "c", "a"]),
                ("b", "", &["a"]),
                ("c", "", &["a"]),
                ("a", "", &[]),
            ],
            Ok(()),
        ),
        (
            &[
                ("x86", "build", &[]),
                ("arm", "build", &[]),
                ("ship", "", &["build"]),
            ],
            Ok(()),
        ),
        // The job `build` is in the group `build`: `after` means the job.
        (
            &[("build", "build", &[]), ("lint", "build", &["build"])],
            Ok(()),
        ),
        (
            &[("a", "", &[]), ("b", "", &["a", "gone"])],
            Err(Disorder::Nowhere { node: 1, entry: 1 }),
        ),
        (
            &[("a", "", &["a"])],
            Err(Disorder::Loop {
                node: 0,
                ids: vec!["a", "a"],
            }),
        ),
        // `start` leads into the loop and is not in it.
        (
            &[
                ("start", "", &["c"]),
                ("a", "", &["b"]),
                ("b", "", &["c"]),
                ("c", "", &["a"]),
            ],
            Err(Disorder::Loop {
                node: 3,
                ids: vec!["c", "a", "b", "c"],
            }),
        ),
        (
            &[("x86", "build", &["ship"]), ("ship", "", &["build"])],
            Err(Disorder::Loop {
                node: 0,
                ids: vec!["x86", "ship", "x86"],
            }),
        ),
        // A node after its own group.
        (
            &[("x86", "build", &["build"])],
            Err(Disorder::Loop {
                node: 0,
                ids: vec!["x86", "x86"],
            }),
        ),
    ];
    for (index, (of, expected)) in cases.into_iter().enumerate() {
        assert_eq!(check(&nodes(of)), expected, "case {index}");
    }
}
