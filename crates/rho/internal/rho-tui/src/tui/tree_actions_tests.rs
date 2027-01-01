use pretty_assertions::assert_eq;

use super::{outline, tree_label};
use rho_sessions::session::tree::{
    DisplayRowOrigin, NodeId, RowPrompt, SessionTreeItem, SessionTreeItemContent,
};

/// A row's prompt, the row it follows, and whether it is on the current path.
type Row<'a> = (&'a str, Option<&'a str>, bool);

/// The outline's labels, top to bottom.
fn labels(rows: &[Row<'_>]) -> Vec<String> {
    let node = |name: &str| NodeId::from_string(name).unwrap();
    let items = rows
        .iter()
        .map(|&(name, parent, on_active_path)| SessionTreeItem {
            id: node(name),
            parent: parent.map(node),
            run: vec![node(name)],
            content: SessionTreeItemContent::Turn {
                prompt: Some(RowPrompt {
                    source: rho_protocol::TreePromptSource::Person,
                    origin: DisplayRowOrigin {
                        node: node(name),
                        row: 0,
                    },
                    key: None,
                    text: Some(name.into()),
                }),
                end: None,
            },
            saved_at: None,
            active: false,
            on_active_path,
        })
        .collect();
    outline(items).iter().map(tree_label).collect()
}

// Covers: a conversation without branches stays flat however long; only a
// branch indents, after the row it split from, whichever of the rows the
// conversation goes on with; past the current place the newest goes on; and
// nesting stops indenting before it takes the row's width.
// Owner: TUI conversation tree (pure outline layout)
#[test]
fn only_a_branch_indents() {
    let cases: [(&str, &[Row<'_>], &[&str]); 4] = [
        (
            "no branches",
            &[
                ("a", None, true),
                ("b", Some("a"), true),
                ("c", Some("b"), true),
            ],
            &["a", "b", "c"],
        ),
        (
            "current path is the older",
            &[
                ("a", None, true),
                ("b", Some("a"), true),
                ("c", Some("b"), true),
                ("x", Some("a"), false),
                ("y", Some("x"), false),
            ],
            &["a", "└ x", "  y", "b", "c"],
        ),
        (
            "past the current place",
            &[
                ("a", None, true),
                ("b", Some("a"), false),
                ("c", Some("a"), false),
                ("d", Some("c"), false),
            ],
            &["a", "└ b", "c", "d"],
        ),
        (
            "a branch of a branch",
            &[
                ("a", None, true),
                ("x", Some("a"), false),
                ("p", Some("x"), false),
                ("q", Some("x"), false),
                ("b", Some("a"), true),
            ],
            &["a", "└ x", "  └ p", "  q", "b"],
        ),
    ];
    for (name, rows, expected) in cases {
        assert_eq!(labels(rows), expected, "{name}");
    }

    // Each row's older follower branches off, so `old` goes one deeper a step.
    let names: Vec<_> = (0..40)
        .map(|at| (format!("old{at}"), format!("new{at}")))
        .collect();
    let mut rows = vec![("root", None, true)];
    let mut parent = "root";
    for (old, new) in &names {
        rows.push((old, Some(parent), false));
        rows.push((new, Some(parent), false));
        parent = old;
    }
    let widest = labels(&rows)
        .iter()
        .map(|label| label.chars().take_while(|ch| !ch.is_alphabetic()).count())
        .max();
    assert_eq!(widest, Some(16));
}
